use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(version, about)]
#[command(propagate_version = true)]
pub struct Cli {
    /// IPv4 or IPv6 address to listen for to for requests. E.g. "127.0.0.1" or "::1".
    #[arg(long, env = "HOST")]
    pub host: String,
    /// Port over which to listen for requests. E.g. "8000".
    #[arg(long, env = "PORT")]
    pub port: String,
    /// If true, logging output will be prettier. This is useful development. If false, output will be JSON.
    #[arg(long, env = "AUTH0LOG2GCP_PRETTY_LOGS")]
    pub pretty_logs: bool,

    /// GCP log resource to write incoming log entries to.
    ///
    /// Examples are like `projects/[PROJECT_ID]/logs/[LOG_ID]`, `organizations/[ORGANIZATION_ID]/logs/[LOG_ID]`, or `folders/[FOLDER_ID]/logs/[LOG_ID]`. Where `[LOG_ID]` is URL encoded like `"projects/my-project-id/logs/syslog"` or `"organizations/123/logs/cloudaudit.googleapis.com%2Factivity"`.
    /// The log resource must already exist. The "logging.logEntries.create" permission is required to whatever resource (e.g. Project or Folder) is recieving log entries.
    #[arg(long, env = "AUTH0LOG2GCP_LOG_NAME")]
    pub log_name: String,
    /// If true, configure log service storage for dry runs.
    #[arg(long, env = "AUTH0LOG2GCP_DRY_RUN")]
    pub dry_run: bool,
    /// GCP Secret Manager secret version name from which to draw for an API key. For example, "projects/PROJECT_ID/secrets/SECRET_ID/versions/latest" If set, request headers under the "x-apikey" field will be checked for this key. If this and "apikey" are unset, no auth is used.
    #[arg(long, conflicts_with = "apikey", env = "AUTH0LOG2GCP_APIKEY_SECRET")]
    pub apikey_secret: Option<String>,
    /// Key to check for in request headers under the "x-apikey" field. No auth is used if this is not set.
    #[arg(long, conflicts_with = "apikey_secret", env = "AUTH0LOG2GCP_APIKEY")]
    pub apikey: Option<String>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    // HTTP server to respond to Auth0 webhook requests containing logging events, publishing events to GCP Pub/Sub.
    Intake(IntakeArgs),
    // HTTP server to parse Auth0 logging events sent from pubsub, submitting to GCP Logging Service
    Parse(ParseArgs),
}

#[derive(Args)]
pub struct IntakeArgs {
    /// GCP Pub/Sub Topic name to publish incoming log entries to.
    ///
    /// Examples are like `projects/my-project-id/topic/my-incoming-events-topic`, i.e. with a format of `projects/[PROJECT_ID]/topics/[TOPIC_ID]`.
    #[arg(long, env = "AUTH0LOG2GCP_TOPIC_NAME")]
    pub topic_name: String,
    /// GCP Secret Manager secret version name from which to draw for an API key. For example, "projects/PROJECT_ID/secrets/SECRET_ID/versions/latest" If set, request headers under the "x-apikey" field will be checked for this key. If this and "apikey" are unset, no auth is used.
    #[arg(long, conflicts_with = "apikey", env = "AUTH0LOG2GCP_APIKEY_SECRET")]
    pub apikey_secret: Option<String>,
    /// Key to check for in request headers under the "x-apikey" field. No auth is used if this is not set.
    #[arg(long, conflicts_with = "apikey_secret", env = "AUTH0LOG2GCP_APIKEY")]
    pub apikey: Option<String>,
    /// Host of Pub/Sub emulator. Use emulator for local development instead of Google Cloud Pub/Sub service.
    #[arg(env = "PUBSUB_EMULATOR_HOST")]
    pub pubsub_emulator_host: Option<String>,
}

#[derive(Args)]
pub struct ParseArgs {
    /// GCP log resource to write incoming log entries to.
    ///
    /// Examples are like `projects/[PROJECT_ID]/logs/[LOG_ID]`, `organizations/[ORGANIZATION_ID]/logs/[LOG_ID]`, or `folders/[FOLDER_ID]/logs/[LOG_ID]`. Where `[LOG_ID]` is URL encoded like `"projects/my-project-id/logs/syslog"` or `"organizations/123/logs/cloudaudit.googleapis.com%2Factivity"`.
    /// The log resource must already exist. The "logging.logEntries.create" permission is required to whatever resource (e.g. Project or Folder) is recieving log entries.
    #[arg(long, env = "AUTH0LOG2GCP_LOG_NAME")]
    pub log_name: String,
    /// If true, configure log service storage for dry runs.
    #[arg(long, env = "AUTH0LOG2GCP_DRY_RUN")]
    pub dry_run: bool,
}
