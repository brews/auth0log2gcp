//! Web server logic.

use std::{sync::Arc, time::Duration};

use anyhow::Context;
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer};
use serde_with::DeserializeAs;
use serde_with::serde_as;
use tokio::net::TcpListener;
use tower_http::{timeout::TimeoutLayer, trace::TraceLayer};
use tracing::{Level, Span, debug, error, info};
use uuid::Uuid;

use crate::{
    auth0::{Auth0RequestJsonArray, Auth0RequestLogEntry},
    service::{IngestError, Ingester},
};
use google_cloud_pubsub::{client::Publisher, model::Message};

/// Setup Persist server router
pub fn setup_persist_router(client: Publisher, apikey: Option<Arc<String>>) -> axum::Router {
    Router::new()
        .route("/logs", post(post_persist_logs))
        .layer(middleware::from_fn_with_state(apikey, auth))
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
        .with_state(client)
}

/// Handler for POST requests with JSON payload giving logging events to be persisted.
async fn post_persist_logs(
    State(client): State<Publisher>,
    Json(payload): Json<Auth0RequestJsonArray>,
) -> Result<StatusCode, PersistError> {
    persist(payload, client).await?;
    Ok(StatusCode::OK)
}

/// Persist the log events, publishing to Pub/Sub topic.
async fn persist(
    log_entries: Auth0RequestJsonArray,
    client: Publisher,
) -> Result<(), PersistError> {
    for event in log_entries.into_iter() {
        let event_string_result = serde_json::to_string(&event);
        let event_string = match event_string_result {
            Ok(s) => s,
            Err(e) => {
                // I don't think this should ever happen because it's from a string but just in case...
                // Note we're also responding as though it's an internal error as this should have been caught when we first parsed the request.
                error!("error" = ?e, "event" = ?event, "error serializing JSON log event into string");
                return Err(PersistError::Internal);
            }
        };

        let message = Message::new().set_data(event_string);
        let publish_result = client.publish(message).await;
        match publish_result {
            Ok(_) => {}
            Err(e) => {
                // Doesn't feel like the error types here are all the ways this could fail... https://docs.rs/google-cloud-pubsub/latest/google_cloud_pubsub/error/enum.PublishError.html
                // Let's do what we can...
                error!("error" = ?e, "error submitting log entry message to pubsub");
                return Err(PersistError::StorageUnavailable);
            }
        }
    }
    // // Spawn one task for every event entry in the payload to submit it to pubsub concurrently...
    // let publish_handlers = payload.0
    //     .iter()
    //     .map(|event| tokio::spawn({
    //         let message = Message::new().set_data(event);
    //         publisher.publish(message)
    //     })
    //     ).collect();

    // // ... handle the result of each submit request in case one fails. If one fails, then we're telling the client the entire request is a failure
    // // Might do debug logging or let client know if there is some backoff or error from pubsub service on any of these messages so it retries.
    // for task in publish_handlers {
    //     match task.await{
    //         Ok(o) => todo!("handle successfull response from server, this might not mean successful publication!")
    //         Err(e) => todo!("handle error response from server")
    //     }
    // }

    // let message = Message::new().set_data("Hello, World!");
    // let message_id = publisher.publish(message).await?;

    Ok(())
}

/// Errors encountered while persisting log entries.
///
/// These allow the webserver to respond with a relevant status code without leaking internal implementation details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PersistError {
    /// Our application errored interally and was unable to recover.
    Internal,
    /// External storage errored or is unavailable.
    StorageUnavailable,
}

impl IntoResponse for PersistError {
    fn into_response(self) -> Response {
        let status_code = match self {
            PersistError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            PersistError::StorageUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        status_code.into_response()
    }
}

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
        .route("/parse_log", post(post_parse_log))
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
async fn post_parse_log(
    State(service): State<Arc<impl Ingester>>,
    Json(payload): Json<PubSubRequest>,
) -> Result<StatusCode, IngestError> {
    service.ingest_entry(payload.message.data).await?;
    Ok(StatusCode::OK)
}

/// Request body recieved from PubSub subscription.
#[derive(Deserialize)]
struct PubSubRequest {
    message: PubSubMessage,
}

/// Data (base64 encoded) and metadata we expect in pubsub messages. Only the encoded data is needed here.
#[serde_as]
#[derive(Deserialize)]
struct PubSubMessage {
    #[serde_as(as = "Base64JsonObject")]
    data: Auth0RequestLogEntry,
}

// /// A single logged event within Auth0's JSON request.
// pub struct PubSubRequestAuth0LogEntry(JsonObject);

/// PubSub message data will send JSON Objects encoded in Base64. This struct helpt to deserialize/decode them to UTF-8 ``JsonObject``.
struct Base64JsonObject;

// Wouldn't need to do this if the data was serde_json::Value, but it needs to be JSON objects to be put into logging service entry data payload.
impl<'de> DeserializeAs<'de, Auth0RequestLogEntry> for Base64JsonObject {
    fn deserialize_as<D>(deserializer: D) -> Result<Auth0RequestLogEntry, D::Error>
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

/// Application web server.
pub struct HttpServer {
    router: axum::Router,
    listener: TcpListener,
}

impl HttpServer {
    /// Construct HttpServer.
    ///
    /// # Panics
    /// This will panic if it is unable to format `host` and `port` into a valid network address, or if it is unable to bind to the address when called.
    pub async fn new(
        service: Arc<impl Ingester>,
        host: String,
        port: String,
        apikey: Option<Arc<String>>,
    ) -> anyhow::Result<Self> {
        // TODO: `server_url` is more of an address spec. Should make it impossible to make a bad address spec.
        let server_url = format!("{host}:{port}");
        // TODO: Change method name or maybe *bind* the server to the address when it will be run. This is a bit heavier than just setting the configurations for everything.
        let listener = tokio::net::TcpListener::bind(server_url)
            .await
            .context("Could not bind server to the address and port")?;

        if apikey.is_some() {
            info!("found apikey, enabling auth check for requests");
        } else {
            info!("no apikey found, disabling auth check for requests");
        }

        Ok(Self {
            router: setup_router(service, apikey),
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

/// Assemble the web server router from various middle layers and endpoint handles.
fn setup_router(service: Arc<impl Ingester>, apikey: Option<Arc<String>>) -> axum::Router {
    // Keeping this as a separate function to make testing easier.
    Router::new()
        .route("/logs", post(post_logs))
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

/// Handler for POST requests with JSON payload giving logging events to be digested.
async fn post_logs(
    State(service): State<Arc<impl Ingester>>,
    Json(payload): Json<Auth0RequestJsonArray>,
) -> StatusCode {
    // Confirm ingestion was successful before responding with success or error.
    let ingestion_result = service.ingest(payload).await;

    match ingestion_result {
        Ok(_) => StatusCode::OK,
        Err(e) => match e {
            IngestError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            IngestError::StorageUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            IngestError::StorageExhausted => StatusCode::TOO_MANY_REQUESTS,
            IngestError::StorageTimeout => StatusCode::GATEWAY_TIMEOUT,
        },
    }
}

/// Handler for GET "ready" requests, checking when the application is ready to serve traffic.
async fn get_ready() -> StatusCode {
    StatusCode::OK
}

/// Middleware to screen access to routes based on key in authorization header.
async fn auth(
    State(apikey): State<Option<Arc<String>>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    // Get apikey from app state, return early if None, because then app isn't doing auth.
    let stored_apikey = match apikey.as_ref() {
        Some(k) => k.as_str(),
        None => {
            debug!("no apikey set, skipping request auth check");
            return Ok(next.run(req).await);
        }
    };

    // Get api key from request header, or bounce as unauthorized.
    let auth_header = req
        .headers()
        .get("x-apikey")
        .and_then(|header| header.to_str().ok());
    let auth_header = if let Some(auth_header) = auth_header {
        auth_header
    } else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    // Check request header against valid key.
    if auth_header == stored_apikey {
        Ok(next.run(req).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Hook so server can gracefully handle shutdown signals.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install terminate signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{TestErrService, TestOkService};
    use axum::{
        body::Body,
        http::{self, Request},
    };
    use serde_json::json;
    use tower::ServiceExt;

    // #[tokio::test]
    // async fn route_ok_on_post_to_root() {
    //     let app = setup_router();

    //     let json_body = json!({
    //         "log_id": "slo",
    //         "client_name": "testcase",
    //         "description": "testdescription",
    //         "environment_name": "testenvironmentname",
    //         "hostname": "testhostname",
    //         "ip": "192.168.0.0.1",
    //     });
    //     println!("{}", &json_body);

    //     // let expected_out = TenantLog::Slo.builder();
    //     // println!(expected_out); // DEBUG
    //     let response = app
    //         .oneshot(
    //             Request::builder()
    //                 .method(http::Method::POST)
    //                 .uri("/")
    //                 .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
    //                 .body(Body::from(
    //                     serde_json::to_vec(&json!(
    //                         {
    //                             "log_id": "slo",
    //                             "client_name": "testcase",
    //                             "description": "testdescription",
    //                             "environment_name": "testenvironmentname",
    //                             "hostname": "testhostname",
    //                             "ip": "192.168.0.0.1",
    //                         }
    //                     ))
    //                     .unwrap(),
    //                 ))
    //                 .unwrap(),
    //         )
    //         .await
    //         .unwrap();

    //     // let response = app
    //     //     .oneshot(
    //     //         Request::builder()
    //     //             .method(http::Method::POST)
    //     //             .uri("/")
    //     //             .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
    //     //             .body(Body::from(
    //     //                 serde_json::to_vec(&json!({"foo": "bar"})).unwrap(),
    //     //             ))
    //     //             .unwrap(),
    //     //     )
    //     //     .await
    //     //     .unwrap();

    //     println!("{:?}", response); // DEBUG
    //     assert_eq!(response.status(), StatusCode::OK);
    // }

    #[tokio::test]
    async fn test_basic_post_logs_service_success() {
        let service = TestOkService();

        let app = setup_router(Arc::new(service), None);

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
        let service = TestOkService();

        let app = setup_router(Arc::new(service), None);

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
        let service = TestErrService(IngestError::Internal);

        let app = setup_router(Arc::new(service), None);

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
    async fn test_post_logs_unavailable_storage_error() {
        let service = TestErrService(IngestError::StorageUnavailable);

        let app = setup_router(Arc::new(service), None);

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
    async fn test_post_logs_exhausted_storage_error() {
        let service = TestErrService(IngestError::StorageExhausted);

        let app = setup_router(Arc::new(service), None);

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

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn test_post_logs_timeout_storage_error() {
        let service = TestErrService(IngestError::StorageTimeout);

        let app = setup_router(Arc::new(service), None);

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

        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    }

    #[tokio::test]
    async fn test_logs_route_rejects_bad_apikey() {
        let service = TestOkService();
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_router(Arc::new(service), Some(Arc::new(apikey)));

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
        let service = TestOkService();
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_router(Arc::new(service), Some(Arc::new(apikey)));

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
        let service = TestOkService();
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_router(Arc::new(service), Some(Arc::new(apikey.clone())));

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
        let service = TestOkService();
        let app = setup_router(Arc::new(service), None);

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
        let service = TestOkService();
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_router(Arc::new(service), Some(Arc::new(apikey.clone())));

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
