mod auth0;
mod cli;
mod core;
mod gcp;
mod google_pubsub;
mod google_secret_manager;
mod service;
mod web;

use crate::cli::{Cli, Commands};
use crate::gcp::Storage;
use crate::google_pubsub::PubSubService;
use crate::google_secret_manager::access_apikey;
use crate::service::Service;
use crate::web::{HttpServer, intake::setup_persist_router, parse::HttpParseServer};
use clap::Parser;
use google_cloud_auth::credentials::anonymous::Builder as Anonymous;
use google_cloud_gax::retry_policy::{Aip194Strict, RetryPolicyExt};
use google_cloud_logging_v2::client::LoggingServiceV2;
use google_cloud_pubsub::client::Publisher;
use google_cloud_secretmanager_v1::client::SecretManagerService;
use std::{sync::Arc, time::Duration};
use tracing::info;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Collect environment variables from any .env file.
    dotenvy::dotenv().ok();

    let args = Cli::parse();

    // Set up logging and tracing level/filters and format.
    let filter_layer = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env_lossy();
    let tracing_base = tracing_subscriber::registry().with(filter_layer);
    if args.pretty_logs {
        tracing_base.with(tracing_subscriber::fmt::layer()).init();
    } else {
        tracing_base
            .with(tracing_subscriber::fmt::layer().json())
            .init();
    }

    info!("starting server");

    match args.command {
        Some(subcommand) => match subcommand {
            Commands::Intake(subcommand_args) => {
                let topic_name = subcommand_args.topic_name;

                info!(
                    topic_name = &topic_name,
                    "publishing log entries to Pub/Sub"
                );

                let client = match subcommand_args.pubsub_emulator_host {
                    None => {
                        Publisher::builder(topic_name)
                            .with_retry_policy(
                                Aip194Strict
                                    .with_attempt_limit(3)
                                    .with_time_limit(Duration::from_secs(5)),
                            )
                            .build()
                            .await?
                    }
                    Some(host) => {
                        let endpoint = format!("http://{host}");
                        info!(
                            endpoint = &endpoint,
                            "using found configuration for Pub/Sub emulator"
                        );

                        Publisher::builder(topic_name)
                            .with_endpoint(endpoint)
                            .with_credentials(Anonymous::new().build())
                            .build()
                            .await?
                    }
                };

                let service = Arc::new(PubSubService { client });

                // Collect any API keys we're using to check requests auth.
                assert!(
                    subcommand_args.apikey.is_none() || subcommand_args.apikey_secret.is_none(),
                    "found two sources for API key and this should be impossible"
                );
                let apikey: Option<Arc<String>> = {
                    if let Some(apikey_secret) = subcommand_args.apikey_secret {
                        // If we need to get the key from Secret Manager...
                        let secret_manager_client = SecretManagerService::builder().build().await?;
                        let secret_key =
                            access_apikey(secret_manager_client, &apikey_secret).await?;
                        Some(Arc::new(secret_key))
                    } else {
                        subcommand_args.apikey.map(Arc::new)
                    }
                };

                let app = setup_persist_router(service, apikey);
                let port = args.port;
                let host = args.host;
                let listener = tokio::net::TcpListener::bind(format!("{host}:{port}")).await?;
                axum::serve(listener, app).await?;
                Ok(())
            }
            Commands::Parse(_subcommand_args) => {
                // Setup access to log storage in GCP, building client with bounded retry policy.
                let logging_client = LoggingServiceV2::builder()
                    .with_retry_policy(Aip194Strict)
                    .build()
                    .await?;

                // Attach log storage to services used by the HTTP server.
                let storage = Storage::new(logging_client, args.log_name, args.dry_run);
                // Services is Arc because this the backend/state with which Axum copies references to on every request.
                let service = Arc::new(Service { storage });

                // Setup the front-facing webserver and run it.
                let server = HttpParseServer::new(service, args.host, args.port).await?;
                server.run().await
            }
        },
        None => {
            // If no sub command is used.

            // Setup access to log storage in GCP, building client with bounded retry policy.
            // Keeping the retry policy terser than usual (15s with 5 retries) because Auth0 says it's looking
            // for the endpoint to respond in <5s.
            // If more time is needed then we should send log entries to Pub/Sub before heavy parsing and sending to Logging Service...
            let client = LoggingServiceV2::builder()
                .with_retry_policy(
                    Aip194Strict
                        .with_attempt_limit(3)
                        .with_time_limit(Duration::from_secs(5)),
                )
                .build()
                .await?;
            // TODO: Add an option for running with offline storage, just print to info -- helps with dev.
            let storage = Storage::new(client, args.log_name, args.dry_run);
            // Attach log storage to services used by the HTTP server.
            // Services is Arc because this the backend/state with which Axum copies references to on every request.
            let service = Arc::new(Service { storage });

            // Collect any API keys we're using to check requests auth.
            assert!(
                args.apikey.is_none() || args.apikey_secret.is_none(),
                "found two sources for API key and this should be impossible"
            );
            let apikey: Option<Arc<String>> = {
                if let Some(apikey_secret) = args.apikey_secret {
                    // If we need to get the key from Secret Manager...
                    let secret_manager_client = SecretManagerService::builder().build().await?;
                    let secret_key = access_apikey(secret_manager_client, &apikey_secret).await?;
                    Some(Arc::new(secret_key))
                } else {
                    args.apikey.map(Arc::new)
                }
            };

            // Setup the front-facing webserver and run it.
            let server = HttpServer::new(service, args.host, args.port, apikey).await?;
            server.run().await
        }
    }
}

// Notes on general design:
//
// - Validate the request is authn/authz, has a bounded size, valid json bad and the minimum fields required. This might include fields for later alerts and processing.
//
// - This is an ingestion layer. It should try to tolerate additions, deletions, missing fields and schema changes without breaking and silently dropping logs.
//
// - Parse each log entry into `serde_json::Value`. Or a struct with optional fields (more rigid option). Preserve the original JSON paylod.
//
// - Extract only what's needed for routing and indexing: log_id, timestamp, log entry type. Leave the rest.
//
// - Prefer to validate more strictly in downstream parsers for specific fields and log entry types.
//
// - Valid JSON but unexpected or unfamiliar log entrys should persist witha "parse/validation issue" marker (label?) or sent to a dead-letter path.
//   It should not be discarded. Alternatively, make a deliberate choice to persist and acknowledge or return an error. Guard against persistent retry loops.
//
// - Malformed JSON should be rejected immediately.
//
// - Unauthenticated requests should be rejected immediately.
//
// - Aim to be fast, small, typed, as needed but without brittle ingestion.
//
// - Only return 2xx after requests, log entrys have been sucessfully persisted. Don't return a successfull status if the log entry might not persist!
//
// - Don't assume exactly-one log entries. Assume at-least-once entries. Use "log_id" to deduplicate. Sounds like Google Logging Service will handle this (it uses timestamp + insert_id).
//
// - Significant process and routing to final destination can happen async after the entry has been initially persisted/ingested successfully.
//   In that case we validate and ship incoming log entries to pub/sub (a buffer), then pub/sub sends it to a parser which ingests it to Google Logging Service.
//
// - Log entries will be recieved in batches. Those are the batches in wich they will be persisted and parsed. The batch is ingested, rejected, parsed as a single entity.
