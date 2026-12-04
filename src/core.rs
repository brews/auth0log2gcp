//! Core data structures for parsed log entries. Incoming log entries should be parsed into these and outgoing log entries should be written to storage from these.
use chrono::{DateTime, Utc};

pub type JsonObject = serde_json::Map<String, serde_json::Value>;

// TODO: Rename to ParsedLogEntries and ParsedLogEntry, as it's not the entire log we're working with, just individual events/records.

#[derive(Debug, PartialEq)]
pub struct ParsedLog {
    pub log_id: Option<String>,
    pub log_type: Option<String>,
    pub timestamp: Option<DateTime<Utc>>,
    pub payload: JsonObject,
}

/// One or more log entries that have been parsed from the raw log data.
#[derive(Debug, PartialEq)]
pub struct ParsedLogs(pub Vec<ParsedLog>);

impl IntoIterator for ParsedLogs {
    type Item = ParsedLog;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
