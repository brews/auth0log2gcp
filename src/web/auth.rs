//! Simple enpoint "API key" layer for web server endpoints.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::Response,
};
use tracing::debug;

/// Middleware to screen access to routes based on key in authorization header.
pub async fn auth(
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
