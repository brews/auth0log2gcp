use clap::Parser;

#[derive(Parser)]
pub struct Cli {
    /// IPv4 or IPv6 address to listen for to for requests. E.g. "127.0.0.1" or "::1".
    #[arg(long, env = "HOST")]
    pub host: String,
    /// Port over which to listen for requests. E.g. "8000".
    #[arg(long, env = "PORT")]
    pub port: String,
    /// GCP log resource to write incoming log entries to.
    ///
    /// Examples are like `projects/[PROJECT_ID]/logs/[LOG_ID]`, `organizations/[ORGANIZATION_ID]/logs/[LOG_ID]`, or `folders/[FOLDER_ID]/logs/[LOG_ID]`. Where `[LOG_ID]` is URL encoded like `"projects/my-project-id/logs/syslog"` or `"organizations/123/logs/cloudaudit.googleapis.com%2Factivity"`.
    /// The log resource must already exist. The "logging.logEntries.create" permission is required to whatever resource (e.g. Project or Folder) is recieving log entries.
    #[arg(long, env = "AUTH0LOG2GCP_LOG_NAME")]
    pub log_name: String,
    /// GCP Secret Manager secret version name from which to draw for an API key. For example, "projects/PROJECT_ID/secrets/SECRET_ID/versions/latest" If set, request headers under the "x-apikey" field will be checked for this key. If this and "apikey" are unset, no auth is used.
    #[arg(long, conflicts_with = "apikey", env = "AUTH0LOG2GCP_APIKEY_SECRET")]
    pub apikey_secret: Option<String>,
    /// Key to check for in request headers under the "x-apikey" field. No auth is used if this is not set.
    #[arg(long, conflicts_with = "apikey_secret", env = "AUTH0LOG2GCP_APIKEY")]
    pub apikey: Option<String>,
    /// If true, configure log service storage for dry runs.
    #[arg(long, env = "AUTH0LOG2GCP_DRY_RUN")]
    pub dry_run: bool,
    /// If true, logging output will be prettier. This is useful development. If false, output will be JSON.
    #[arg(long, env = "AUTH0LOG2GCP_PRETTY_LOGS")]
    pub pretty_logs: bool,
}

// impl Config {
//     /// Loads application configuration into memory from environment variables.
//     ///
//     /// Requires `HOST`, `PORT`, and `AUTH0LOG2GCP_LOG_NAME` environment variables to be set.
//     /// Request headers will be checked for matching key if `AUTH0LOG2GCP_APIKEY` is set, otherwise the application does not check requests for authorization.
//     /// If `AUTH0LOG2GCP_DRYRUN` is set at all, the log storage service will be configured to run in "dry run" mode. If `AUTH0LOG2GCP_PRETTY_LOGS` is set at all, logs will be output in text rather than the default JSON. This can be helpful for logging.
//     ///
//     /// # Panics
//     /// Panics if required environment variables are not set.
//     pub fn load_from_env() -> Config {
//         let host = std::env::var("HOST").expect("required HOST environment variable is not set");
//         let port = std::env::var("PORT").expect("required PORT environment variable is not set");
//         let log_name = std::env::var("AUTH0LOG2GCP_LOG_NAME")
//             .expect("required AUTH0LOG2GCP_LOG_NAME environment variable is not set");
//         let apikey: Option<String> = std::env::var("AUTH0LOG2GCP_APIKEY").ok();
//         let dry_run: bool = std::env::var("AUTH0LOG2GCP_DRYRUN").is_ok();
//         let pretty_logs: bool = std::env::var("AUTH0LOG2GCP_PRETTY_LOGS").is_ok();

//         Config {
//             host,
//             port,
//             log_name,
//             apikey,
//             dry_run,
//             pretty_logs,
//         }
//     }
