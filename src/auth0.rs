//! Logic related to incoming Auth0 log event request to the web server and how that gets parsed into parsed log entries.

use axum::body::Bytes;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::core::{JsonObject, ParsedLog, ParsedLogs};

/// Auth0 log entries
#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(untagged)]
pub enum Auth0LogEntries {
    JsonArray(Auth0RequestJsonArray),
    JsonObject(Auth0RequestJsonObject),
}

impl Auth0LogEntries {
    /// Returns the number of log entries.
    pub fn len(&self) -> usize {
        match self {
            Auth0LogEntries::JsonArray(x) => x.0.len(),
            Auth0LogEntries::JsonObject(x) => x.logs.len(),
        }
    }
}

impl TryFrom<Auth0LogEntries> for Bytes {
    type Error = serde_json::Error;

    fn try_from(item: Auth0LogEntries) -> Result<Self, Self::Error> {
        match item {
            Auth0LogEntries::JsonArray(x) => Self::try_from(x),
            Auth0LogEntries::JsonObject(x) => Self::try_from(x),
        }
    }
}

impl From<Auth0LogEntries> for ParsedLogs {
    fn from(item: Auth0LogEntries) -> Self {
        match item {
            Auth0LogEntries::JsonArray(x) => Self::from(x),
            Auth0LogEntries::JsonObject(x) => Self::from(x),
        }
    }
}

impl IntoIterator for Auth0LogEntries {
    type Item = Auth0RequestLogEntry;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        match self {
            Auth0LogEntries::JsonArray(x) => x.into_iter(),
            Auth0LogEntries::JsonObject(x) => x.into_iter(),
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Auth0RequestJsonObject {
    logs: Vec<Auth0RequestLogEntry>,
}

impl TryFrom<Auth0RequestJsonObject> for Bytes {
    type Error = serde_json::Error;

    fn try_from(item: Auth0RequestJsonObject) -> Result<Self, Self::Error> {
        let item_vec = serde_json::to_vec(&item)?;
        Ok(Bytes::from(item_vec))
    }
}

impl From<Auth0RequestJsonObject> for ParsedLogs {
    fn from(item: Auth0RequestJsonObject) -> Self {
        ParsedLogs(item.logs.into_iter().map(ParsedLog::from).collect())
    }
}

impl IntoIterator for Auth0RequestJsonObject {
    type Item = Auth0RequestLogEntry;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.logs.into_iter()
    }
}

/// Valid JSON array holding multiple JSON objects that represent unparsed log entries from Auth0.
///
/// Auth0 log streaming can stream log events to be in different formats. This is specifically the JSON-array flavor.
///
/// This makes no assertions about how the objects *within* the array representing individual log entries are formatted, as long as they are valid JSON.
#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Auth0RequestJsonArray(pub Vec<Auth0RequestLogEntry>);

// Needed to submit as pubsub message.
impl TryFrom<Auth0RequestJsonArray> for Bytes {
    type Error = serde_json::Error;

    fn try_from(item: Auth0RequestJsonArray) -> Result<Self, Self::Error> {
        let item_vec = serde_json::to_vec(&item)?;
        Ok(Bytes::from(item_vec))
    }
}

impl From<Auth0RequestJsonArray> for ParsedLogs {
    fn from(item: Auth0RequestJsonArray) -> Self {
        ParsedLogs(item.into_iter().map(ParsedLog::from).collect())
    }
}

impl IntoIterator for Auth0RequestJsonArray {
    type Item = Auth0RequestLogEntry;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// A single logged event within Auth0's JSON request.
#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Auth0RequestLogEntry(JsonObject);

impl From<Auth0RequestLogEntry> for ParsedLog {
    fn from(item: Auth0RequestLogEntry) -> Self {
        parse_entry(item.0)
    }
}

fn parse_entry(payload: JsonObject) -> ParsedLog {
    let payload_copy = payload.clone();

    let key_fields_result: Result<LogRequest, serde_json::Error> =
        serde_json::from_value(payload.into());
    // Get the info we need to pull from the log entry body.
    // Copying the data because otherwise it's consumed and it needs to be stored again in the payload field of the output.

    // Check we can get key root fields from the log entry.
    let key_fields = match key_fields_result {
        Ok(x) => x,
        Err(e) => {
            // If we couldnt get the key root fields then we can only log this and return a parsed log entry with a payload and nothing else...
            // This shouldnt happen as LogRequest should have `None` for these fields but we're doing this just to be sure.
            warn!("unable to parse root fields from JSON request payload due to {e}");
            return ParsedLog {
                log_id: None,
                log_type: None,
                timestamp: None,
                payload: payload_copy,
            };
        }
    };

    // Get log_type and date if key_fields.data is available.
    // There has to be a better way to do this...
    let mut log_type = None;
    let mut date = None;
    if let Some(d) = key_fields.data {
        log_type = d.log_type;

        if let Some(date_string) = d.date {
            date = Some(String::from(&date_string));
        } else {
            warn!("unable to find date record in raw log entry from which to create a timestamp");
        }
    };

    ParsedLog {
        log_id: key_fields.log_id,
        log_type,
        timestamp: date,
        payload: payload_copy,
    }
}

/// Hard-typed fields to try to grab from the JSON body of Auth0's request. This should be a the root of entry for each individual log, *not* the root of the entire JSON body.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct LogRequest {
    log_id: Option<String>,
    data: Option<LogRequestData>,
}

/// Hard-type fields the application will try to parse from the "data" object of each individual log entry.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct LogRequestData {
    #[serde(rename = "type")]
    log_type: Option<String>,
    date: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD_PAYLOAD: &str = r#"{
      "log_id": "example-log-id-12345",
      "data": {
        "date": "2025-06-03T19:08:26.548Z",
        "type": "example_event",
        "description": "Example event description",
        "client_id": "client-123",
        "client_name": "Example Client",
        "user_id": "user-456",
        "ip": "54.184.241.96",
        "log_id": "log-789",
        "details": {
          "first_name": "YlDIX7A97iyfUXTq",
          "last_name": "vX7026eIrLNFdaUp",
          "email": "ihRyBsWs7dfXafOB",
          "phone": "eW5DRBsFcL6rVzlW",
          "address": "v6WTS2PzZ4mXBACW",
          "username": "4URqCsQVDlh9jIsV"
        }
      }
    }"#;

    const BAD_PAYLOAD: &str = r#"{"data": {}}"#;

    #[test]
    fn test_requestjsonarray_elements_are_relaxed() {
        // The key is that payload is valid JSON str with an array of objects of different structures.
        let payload: &str = r#"[{
          "log_id": "example-log-id-12345",
          "data": {
            "date": "2025-06-03T19:08:26.548Z",
            "type": "example_event",
            "description": "Example event description",
            "client_id": "client-123",
            "client_name": "Example Client",
            "user_id": "user-456",
            "ip": "54.184.241.96",
            "log_id": "log-789",
            "details": {
              "first_name": "YlDIX7A97iyfUXTq",
              "last_name": "vX7026eIrLNFdaUp",
              "email": "ihRyBsWs7dfXafOB",
              "phone": "eW5DRBsFcL6rVzlW",
              "address": "v6WTS2PzZ4mXBACW",
              "username": "4URqCsQVDlh9jIsV"
            }
          }
        },
        {"foo": "bar"}]"#;

        let _deserialized: Auth0RequestJsonArray = serde_json::from_str(payload).unwrap();
    }

    #[test]
    fn test_auth0logentries_requestjsonarray_len() {
        let payload_str: &str = r#"[{
          "log_id": "example-log-id-12345",
          "data": {
            "date": "2025-06-03T19:08:26.548Z",
            "type": "example_event",
            "description": "Example event description",
            "client_id": "client-123",
            "client_name": "Example Client",
            "user_id": "user-456",
            "ip": "54.184.241.96",
            "log_id": "log-789",
            "details": {
              "first_name": "YlDIX7A97iyfUXTq",
              "last_name": "vX7026eIrLNFdaUp",
              "email": "ihRyBsWs7dfXafOB",
              "phone": "eW5DRBsFcL6rVzlW",
              "address": "v6WTS2PzZ4mXBACW",
              "username": "4URqCsQVDlh9jIsV"
            }
          }
        }, {}]"#;
        let log_entries: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        assert_eq!(log_entries.len(), 2)
    }

    #[test]
    fn test_auth0logentries_requestjsonobject_len() {
        let payload_str: &str = r#"{"logs":[{
          "log_id": "example-log-id-12345",
          "data": {
            "date": "2025-06-03T19:08:26.548Z",
            "type": "example_event",
            "description": "Example event description",
            "client_id": "client-123",
            "client_name": "Example Client",
            "user_id": "user-456",
            "ip": "54.184.241.96",
            "log_id": "log-789",
            "details": {
              "first_name": "YlDIX7A97iyfUXTq",
              "last_name": "vX7026eIrLNFdaUp",
              "email": "ihRyBsWs7dfXafOB",
              "phone": "eW5DRBsFcL6rVzlW",
              "address": "v6WTS2PzZ4mXBACW",
              "username": "4URqCsQVDlh9jIsV"
            }
          }
        }, {}]}"#;
        let log_entries: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        assert_eq!(log_entries.len(), 2)
    }

    #[test]
    fn test_requestjsonarray_into_parsedlogs() {
        // Payload has two log objects: one with all the fields, another with no fields.
        let payload_str: &str = r#"[{
          "log_id": "example-log-id-12345",
          "data": {
            "date": "2025-06-03T19:08:26.548Z",
            "type": "example_event",
            "description": "Example event description",
            "client_id": "client-123",
            "client_name": "Example Client",
            "user_id": "user-456",
            "ip": "54.184.241.96",
            "log_id": "log-789",
            "details": {
              "first_name": "YlDIX7A97iyfUXTq",
              "last_name": "vX7026eIrLNFdaUp",
              "email": "ihRyBsWs7dfXafOB",
              "phone": "eW5DRBsFcL6rVzlW",
              "address": "v6WTS2PzZ4mXBACW",
              "username": "4URqCsQVDlh9jIsV"
            }
          }
        }, {}]"#;

        // Manually creating the expected ParsedLogs output.
        // First, it needs to be valid JSON -- we get this by turning the payload str into `serde_json::Value`.
        let expected_json_array: serde_json::Value = serde_json::from_str(payload_str).unwrap();
        // Need to define the guts of the JSON as a vector here because we can't do it below when we instantiate the proper `ParsedLogs` output we expect.
        let parsedlogs = vec![
            ParsedLog {
                log_type: Some(String::from("example_event")),
                log_id: Some(String::from("example-log-id-12345")),
                timestamp: Some(String::from("2025-06-03T19:08:26.548Z")),
                payload: expected_json_array[0].as_object().unwrap().to_owned(),
            },
            ParsedLog {
                log_type: None,
                log_id: None,
                timestamp: None,
                payload: expected_json_array[1].as_object().unwrap().to_owned(),
            },
        ];
        let expected = ParsedLogs(parsedlogs);

        // Input is JSON array we'd expect in the body of a request from auth0.
        let input_json_array: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        let actual = ParsedLogs::from(input_json_array);

        assert_eq!(actual, expected)
    }

    #[test]
    fn test_requestjsonobject_into_parsedlogs() {
        // Payload has two log objects: one with all the fields, another with no fields.
        // This format is like Auth0's when using "JSON object" requests.
        let payload_str: &str = r#"{"logs":[{
          "log_id": "example-log-id-12345",
          "data": {
            "date": "2025-06-03T19:08:26.548Z",
            "type": "example_event",
            "description": "Example event description",
            "client_id": "client-123",
            "client_name": "Example Client",
            "user_id": "user-456",
            "ip": "54.184.241.96",
            "log_id": "log-789",
            "details": {
              "first_name": "YlDIX7A97iyfUXTq",
              "last_name": "vX7026eIrLNFdaUp",
              "email": "ihRyBsWs7dfXafOB",
              "phone": "eW5DRBsFcL6rVzlW",
              "address": "v6WTS2PzZ4mXBACW",
              "username": "4URqCsQVDlh9jIsV"
            }
          }
        }, {}]}"#;

        // Manually creating the expected ParsedLogs output.
        // First, it needs to be valid JSON -- we get this by turning the payload str into `serde_json::Value`.
        let expected_json_object: serde_json::Value = serde_json::from_str(payload_str).unwrap();
        // Need to define the guts of the JSON as a vector here because we can't do it below when we instantiate the proper `ParsedLogs` output we expect.
        let parsedlogs = vec![
            ParsedLog {
                log_type: Some(String::from("example_event")),
                log_id: Some(String::from("example-log-id-12345")),
                timestamp: Some(String::from("2025-06-03T19:08:26.548Z")),
                payload: expected_json_object["logs"][0]
                    .as_object()
                    .unwrap()
                    .to_owned(),
            },
            ParsedLog {
                log_type: None,
                log_id: None,
                timestamp: None,
                payload: expected_json_object["logs"][1]
                    .as_object()
                    .unwrap()
                    .to_owned(),
            },
        ];
        let expected = ParsedLogs(parsedlogs);

        // Input is JSON array we'd expect in the body of a request from auth0.
        let input_json_array: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        let actual = ParsedLogs::from(input_json_array);

        assert_eq!(actual, expected)
    }

    #[test]
    fn test_partial_struc_hydration_on_good_payload() {
        let expected = LogRequest {
            log_id: Some(String::from("example-log-id-12345")),
            data: Some(LogRequestData {
                log_type: Some(String::from("example_event")),
                date: Some(String::from("2025-06-03T19:08:26.548Z")),
            }),
        };
        let actual: LogRequest = serde_json::from_str(GOOD_PAYLOAD).unwrap();
        assert_eq!(actual, expected)
    }

    #[test]
    fn test_partial_struc_hydration_without_date() {
        // Note, we're missing the date field...
        let payload_str: &str = r#"{
          "log_id": "example-log-id-12345",
          "data": {
            "type": "example_event",
            "description": "Example event description",
            "client_id": "client-123",
            "client_name": "Example Client",
            "user_id": "user-456",
            "ip": "54.184.241.96",
            "log_id": "log-789",
            "details": {
              "first_name": "YlDIX7A97iyfUXTq",
              "last_name": "vX7026eIrLNFdaUp",
              "email": "ihRyBsWs7dfXafOB",
              "phone": "eW5DRBsFcL6rVzlW",
              "address": "v6WTS2PzZ4mXBACW",
              "username": "4URqCsQVDlh9jIsV"
            }
          }
        }"#;

        let expected = LogRequest {
            log_id: Some(String::from("example-log-id-12345")),
            data: Some(LogRequestData {
                log_type: Some(String::from("example_event")),
                date: None,
            }),
        };
        let actual: LogRequest = serde_json::from_str(payload_str).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn test_partial_struc_hydration_on_bad_payload() {
        let expected = LogRequest {
            log_id: None,
            data: Some(LogRequestData {
                log_type: None,
                date: None,
            }),
        };
        let actual: LogRequest = serde_json::from_str(BAD_PAYLOAD).unwrap();
        assert_eq!(actual, expected)
    }

    #[test]
    fn test_auth0request_from_array_bytes() {
        let payload_str = r#"[{"foo":"bar"}]"#;
        let expected = payload_str.as_bytes();

        let log_entries: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        let actual = Bytes::try_from(log_entries).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn test_auth0request_from_object_bytes() {
        let payload_str = r#"{"logs":[{"foo":"bar"}]}"#;
        let expected = payload_str.as_bytes();

        let log_entries: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        let actual = Bytes::try_from(log_entries).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn test_auth0request_array_into_iter() {
        let payload_str = r#"[{"foo":"bar"},{"bar":"foo"}]"#;
        let log_entries: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        let mut iter = log_entries.into_iter();

        assert_eq!(
            iter.next(),
            Some(Auth0RequestLogEntry(
                serde_json::from_str(r#"{"foo": "bar"}"#).unwrap()
            ))
        );
        assert_eq!(
            iter.next(),
            Some(Auth0RequestLogEntry(
                serde_json::from_str(r#"{"bar": "foo"}"#).unwrap()
            ))
        );
        assert_eq!(iter.next(), None);
    }

    #[test]
    fn test_auth0request_object_into_iter() {
        let payload_str = r#"{"logs":[{"foo":"bar"},{"bar":"foo"}]}"#;
        let log_entries: Auth0LogEntries = serde_json::from_str(payload_str).unwrap();
        let mut iter = log_entries.into_iter();

        assert_eq!(
            iter.next(),
            Some(Auth0RequestLogEntry(
                serde_json::from_str(r#"{"foo": "bar"}"#).unwrap()
            ))
        );
        assert_eq!(
            iter.next(),
            Some(Auth0RequestLogEntry(
                serde_json::from_str(r#"{"bar": "foo"}"#).unwrap()
            ))
        );
        assert_eq!(iter.next(), None);
    }
}
