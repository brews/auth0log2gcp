//! Logic relating to writing parsed log entries to Google Cloud (GCP) logging service for storage.

use google_cloud_api::model::MonitoredResource;
use google_cloud_gax::error::rpc::Code;
use google_cloud_logging_v2::{client::LoggingServiceV2, model::LogEntry};
use google_cloud_wkt::Timestamp;
use tracing::{debug, error, info, warn};

use crate::{
    core::{ParsedLog, ParsedLogs},
    service::IngestError,
};

// Used to set labels on log entries, giving the app version it was ingested with.
// Cargo sets these env vars at compile time.
const APP_VERSION: &str = concat!(env!("CARGO_BIN_NAME"), " ", env!("CARGO_PKG_VERSION"));

impl From<ParsedLog> for LogEntry {
    fn from(val: ParsedLog) -> Self {
        debug!("Converting ParsedLog into LogEntry: {val:?}");
        let mut labels: Vec<(String, String)> = Vec::new();

        // Try to get wkt timestamp from what's in the parsed log entry. If parsing fails, it's `None`, errors are logged, and warning labels are added to what gets attached to the logged entity.
        let timestamp = match val.timestamp {
            Some(t) => {
                // There is a timestamp, try to parse it into Google's WKT timestamp...
                match Timestamp::try_from(t) {
                    Ok(wkt_timestamp) => Some(wkt_timestamp),
                    Err(e) => {
                        warn!(
                            "Unable to create timestamp for GCP log entry from {t} for parsed log entry, error {e}. Recovering and labeling log entry with as having an unparsable timestamp."
                        );
                        labels.push((
                            String::from("auth0log2gcp/warning_unparsable_timestamp"),
                            String::from("true"),
                        ));
                        None
                    }
                }
            }
            // No timestamp was found on the parsed log entry...
            None => {
                labels.push((
                    String::from("auth0log2gcp/warning_no_timestamp"),
                    String::from("true"),
                ));
                None
            }
        };

        let mut entry = LogEntry::new()
            .set_json_payload(val.payload)
            .set_or_clear_timestamp(timestamp);

        if let Some(id) = val.log_id {
            entry = entry.set_insert_id(id);
        } else {
            // Set label for missing log ID.
            labels.push((
                String::from("auth0log2gcp/warning_no_log_id"),
                String::from("true"),
            ));
        }

        // Parse the log_type field to set the severity level of the log entry. Maybe read in a TOML for this?

        // Set all the labels for this particular entry.
        entry = entry.set_labels(labels);
        debug!("Converted ParsedLog into LogEntry: {entry:?}");
        entry
    }
}

/// Backend log storage for parsed log entries in GCP Logging Service V2.
///
/// Prefer using the [`new`] constructor as this reports status and configuration.
#[derive(Debug, Clone)]
pub struct Storage {
    /// GCP logging service client to write log entries.
    pub client: LoggingServiceV2,
    /// GCP log resource name used to write all log entries.
    ///
    /// Examples are like `projects/[PROJECT_ID]/logs/[LOG_ID]`, `organizations/[ORGANIZATION_ID]/logs/[LOG_ID]`, or `folders/[FOLDER_ID]/logs/[LOG_ID]`. Where `[LOG_ID]` is URL encoded like `"projects/my-project-id/logs/syslog"` or `"organizations/123/logs/cloudaudit.googleapis.com%2Factivity"`.
    /// The "logging.logEntries.create" permission is required to whatever resource (e.g. Project or Folder) is recieving log entries.
    /// This value is passed to `log_name in the GCP LoggingServiceV2 library. See (log_name)[https://docs.rs/google-cloud-logging-v2/latest/google_cloud_logging_v2/model/struct.WriteLogEntriesRequest.html#structfield.log_name] in the GCP LoggingServiceV2 library for details.
    pub log_name: String,
    pub dry_run: bool,
}

impl Storage {
    /// Construct Storage, with configuration status written to logging.
    pub fn new(client: LoggingServiceV2, log_name: String, dry_run: bool) -> Self {
        info!("storage configured to write to log {log_name}");
        if dry_run {
            info!("storage configured for dry run");
        }
        Storage {
            client,
            log_name,
            dry_run,
        }
    }

    /// Persist parsed entries to GCP Logging Service storage.
    pub async fn write(&self, log_entries: ParsedLogs) -> Result<(), IngestError> {
        let n = log_entries.0.len();

        // Labels attached to all log entries sent to GCP logging service.
        let common_labels: Vec<(String, String)> = vec![(
            String::from("auth0log2gcp/version"),
            String::from(APP_VERSION),
        )];

        // Defining the required "monitored resource", intended to represent the resource creating the log entry.
        // We're using generic_tas as opposed to generic_node because these events are not from a specific persistent system.
        let monitored_resource = MonitoredResource::new()
            .set_type("generic_task")
            .set_labels([("namespace", "auth0")]);

        let write_result = self
            .client
            .write_log_entries()
            .set_entries(log_entries)
            .set_resource(monitored_resource)
            .set_log_name(&self.log_name)
            .set_labels(common_labels)
            .set_dry_run(self.dry_run)
            .send()
            .await;

        match write_result {
            Ok(_) => {
                info!(n_entries = n, log = self.log_name, "submitted log entries");
                Ok(())
            }
            Err(e) => {
                // For help see https://docs.cloud.google.com/logging/docs/reference/v2/rpc/google.rpc for details.
                // Also see the "troubleshooting" notes in https://docs.rs/google-cloud-logging-v2/latest/google_cloud_logging_v2/struct.Error.html
                if let Some(status) = e.status() {
                    // Google Cloud Services return a detailed status message. Use that to log and handle the error if it's in the response.
                    error!("error" = ?e, "error_status" = ?status, "error_message" = ?status.message, "error_code" = ?status.code, "log" = self.log_name, "service error submitting log entries to backend log service");
                    // // Old message, not sure I like it.
                    // error!(
                    //     "encountered service error while submitting log entries to {}: {e}, additional details: {:?}",
                    //     self.log_name, &status
                    // );

                    match status.code {
                        Code::DeadlineExceeded => Err(IngestError::StorageTimeout),
                        Code::ResourceExhausted => Err(IngestError::StorageExhausted),
                        _ => Err(IngestError::StorageUnavailable),
                    }
                } else {
                    // If the error has no status, it's most likely a client-side generated error.
                    error!("error" = ?e, "log" = self.log_name, "error submitting log entries to backend log service");
                    // // Old error message. Not sure I like it.
                    // error!(
                    //     "error without status information while submitting log entries to {}: {e}",
                    //     self.log_name
                    // );
                    if e.is_timeout() {
                        // Request wasn't completed before it's deadline. The request may or may not have completed.
                        Err(IngestError::StorageTimeout)
                    } else if e.is_exhausted() {
                        // The request couldn't complete before the retry policy expired. This might be from multiple server-side errors.
                        Err(IngestError::StorageExhausted)
                    } else if e.is_deserialization() {
                        // The response from the server couldn't be deserialized. Usually bugs in client lib or rarely the backend service.
                        Err(IngestError::Internal)
                    } else if e.is_serialization() {
                        // Could not serialize the request and so the request was never made. This is never transient.
                        Err(IngestError::Internal)
                    } else {
                        // Catch-all for anything else that could go wrong.
                        Err(IngestError::StorageUnavailable)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core::JsonObject;
    use chrono::{DateTime, TimeZone, Utc};
    use google_cloud_gax::response::Response;
    use google_cloud_gax::{error::rpc::Status, options::RequestOptions};
    use google_cloud_logging_v2::{
        Error,
        model::{WriteLogEntriesRequest, WriteLogEntriesResponse},
    };
    use google_cloud_wkt::Struct;

    use super::*;

    mockall::mock! {
        /// Mock GCP LoggingServiceV2 client for testing.
        #[derive(Debug)]
        pub LoggingServiceV2 {}

        impl google_cloud_logging_v2::stub::LoggingServiceV2 for LoggingServiceV2 {
            async fn write_log_entries(&self, _req: WriteLogEntriesRequest, _options: RequestOptions) -> google_cloud_gax::Result<Response<WriteLogEntriesResponse>>;
        }
    }

    #[tokio::test]
    async fn test_basic_parsedlog_into_logentry() {
        let input_payload: JsonObject = serde_json::from_str(r#"{"foobar": 123}"#).unwrap();
        let input_parsed_log = ParsedLog {
            log_id: Some(String::from("example-log-id-12345")),
            log_type: None,
            timestamp: None,
            payload: input_payload,
        };

        let _gcp_log_entry: LogEntry = input_parsed_log.into();
    }

    /// When creating a LogEntry from ParsedLog, if the parsed log has no timestamp the LogEntry should have a label warning there was no timestamp.
    #[test]
    fn test_label_added_for_missing_timestamp() {
        let input_parsed_log = ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        };

        let gcp_log_entry: LogEntry = input_parsed_log.into();

        assert_eq!(gcp_log_entry.timestamp, None);
        assert_eq!(
            gcp_log_entry
                .labels
                .get("auth0log2gcp/warning_no_timestamp"),
            Some(&String::from("true"))
        );
    }

    /// In LogEntry from ParsedLog, if the parsed log has no log_id the LogEntry should have a label warning log_id was missing.
    #[test]
    fn test_label_added_for_missing_log_id() {
        let input_parsed_log = ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        };

        let gcp_log_entry: LogEntry = input_parsed_log.into();
        //
        // Apparently this is how it shows insert_id wasn't set...
        assert_eq!(gcp_log_entry.insert_id, "");
        assert_eq!(
            gcp_log_entry
                .labels
                .get(&String::from("auth0log2gcp/warning_no_log_id")),
            Some(&String::from("true"))
        );
    }

    /// In LogEntry from ParsedLog, if the parsed log has unparsable timestamp the LogEntry should have a label warning timestamp was unparseable.
    #[test]
    fn test_label_added_for_unparsable_timestamp() {
        // Trying to come up with a datetime we can use in chrono but Google won't accept...
        let dt: DateTime<Utc> = Utc.with_ymd_and_hms(99999, 1, 1, 0, 0, 0).unwrap();

        let input_parsed_log = ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: Some(dt),
            payload: serde_json::from_str("{}").unwrap(),
        };

        let gcp_log_entry: LogEntry = input_parsed_log.into();

        assert_eq!(gcp_log_entry.timestamp, None);
        assert_eq!(
            gcp_log_entry
                .labels
                .get(&String::from("auth0log2gcp/warning_unparsable_timestamp")),
            Some(&String::from("true"))
        );
    }

    /// In LogEntry from ParsedLog, JSON paylod should be passed through.
    #[test]
    fn test_logentry_passed_json_payload() {
        let input_payload: JsonObject = serde_json::from_str(r#"{"foo": "bar"}"#).unwrap();
        let input_parsed_log = ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: input_payload.clone(),
        };
        let output_payload: Box<Struct> = input_payload.into();

        let gcp_log_entry: LogEntry = input_parsed_log.into();

        assert_eq!(gcp_log_entry.json_payload().unwrap(), &output_payload);
    }

    #[tokio::test]
    async fn test_basic_successful_log_write() {
        let input_payload: JsonObject =
            serde_json::from_str(r#"{"log_id": "example-log-id-12345", "data": {}}"#).unwrap();
        let log_entries = vec![ParsedLog {
            log_id: Some(String::from("example-log-id-12345")),
            log_type: None,
            timestamp: None,
            payload: input_payload,
        }];

        let mut mock = MockLoggingServiceV2::new();
        mock.expect_write_log_entries()
            .withf(move |r, _|
                // Stuff to check on the thing getting passed in.
                r.log_name == "foobar")
            .return_once(|_, _| Ok(Response::from(WriteLogEntriesResponse::default())));

        let storage = Storage {
            client: LoggingServiceV2::from_stub(mock),
            log_name: String::from("foobar"),
            dry_run: true,
        };

        let write_results = storage.write(ParsedLogs(log_entries)).await;
        assert_eq!(write_results, Ok(()));
    }

    #[tokio::test]
    async fn test_log_write_notfound_service_error() {
        let log_entries = vec![ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        }];

        let mut mock = MockLoggingServiceV2::new();
        mock.expect_write_log_entries()
            .withf(move |r, _|
                // Stuff to check on the thing getting passed in.
                r.log_name == "foobar")
            .return_once(|_, _| {
                Err(Error::service(
                    Status::default()
                        .set_code(Code::NotFound)
                        .set_message("NOT FOUND"),
                ))
            });

        let storage = Storage {
            client: LoggingServiceV2::from_stub(mock),
            log_name: String::from("foobar"),
            dry_run: true,
        };

        let write_results = storage.write(ParsedLogs(log_entries)).await;
        assert_eq!(write_results, Err(IngestError::StorageUnavailable));
    }

    #[tokio::test]
    async fn test_log_write_deadlineexceeded_service_error() {
        let log_entries = vec![ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        }];

        let mut mock = MockLoggingServiceV2::new();
        mock.expect_write_log_entries()
            .withf(move |r, _|
                // Stuff to check on the thing getting passed in.
                r.log_name == "foobar")
            .return_once(|_, _| {
                Err(Error::service(
                    Status::default()
                        .set_code(Code::DeadlineExceeded)
                        .set_message("DEADLINE EXCEEDED"),
                ))
            });

        let storage = Storage {
            client: LoggingServiceV2::from_stub(mock),
            log_name: String::from("foobar"),
            dry_run: true,
        };

        let write_results = storage.write(ParsedLogs(log_entries)).await;
        assert_eq!(write_results, Err(IngestError::StorageTimeout));
    }

    #[tokio::test]
    async fn test_log_write_resourceexhausted_service_error() {
        let log_entries = vec![ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        }];

        let mut mock = MockLoggingServiceV2::new();
        mock.expect_write_log_entries()
            .withf(move |r, _|
                // Stuff to check on the thing getting passed in.
                r.log_name == "foobar")
            .return_once(|_, _| {
                Err(Error::service(
                    Status::default()
                        .set_code(Code::ResourceExhausted)
                        .set_message("RESOURCE EXHAUSTED"),
                ))
            });

        let storage = Storage {
            client: LoggingServiceV2::from_stub(mock),
            log_name: String::from("foobar"),
            dry_run: true,
        };

        let write_results = storage.write(ParsedLogs(log_entries)).await;
        assert_eq!(write_results, Err(IngestError::StorageExhausted));
    }

    #[tokio::test]
    async fn test_log_write_timeout_client_error() {
        let log_entries = vec![ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        }];

        let mut mock = MockLoggingServiceV2::new();
        mock.expect_write_log_entries()
            .withf(move |r, _|
                // Stuff to check on the thing getting passed in.
                r.log_name == "foobar")
            .return_once(|_, _| Err(Error::timeout("This is a timeout")));

        let storage = Storage {
            client: LoggingServiceV2::from_stub(mock),
            log_name: String::from("foobar"),
            dry_run: true,
        };

        let write_results = storage.write(ParsedLogs(log_entries)).await;
        assert_eq!(write_results, Err(IngestError::StorageTimeout));
    }

    #[tokio::test]
    async fn test_log_write_exhausted_client_error() {
        let log_entries = vec![ParsedLog {
            log_id: None,
            log_type: None,
            timestamp: None,
            payload: serde_json::from_str("{}").unwrap(),
        }];

        let mut mock = MockLoggingServiceV2::new();
        mock.expect_write_log_entries()
            .withf(move |r, _|
                // Stuff to check on the thing getting passed in.
                r.log_name == "foobar")
            .return_once(|_, _| Err(Error::exhausted("too many retry attempts")));

        let storage = Storage {
            client: LoggingServiceV2::from_stub(mock),
            log_name: String::from("foobar"),
            dry_run: true,
        };

        let write_results = storage.write(ParsedLogs(log_entries)).await;
        assert_eq!(write_results, Err(IngestError::StorageExhausted));
    }
}
