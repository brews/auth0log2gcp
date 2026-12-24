//! Logic for various services this application provides.

// It may not be worth having this extra layer of abstraction (service) here...

use crate::core::{ParsedLog, ParsedLogs};
use crate::gcp::Storage;

/// Trait for thing that ingests raw log entries.
pub trait Ingester: Clone + Send + Sync + 'static {
    /// Ingest payload of raw logs.
    // implemented like this because needs to be async + Send...
    fn ingest<T: Into<ParsedLogs> + Send>(
        &self,
        payload: T,
    ) -> impl Future<Output = Result<(), IngestError>> + Send;

    fn ingest_entry<T: Into<ParsedLog> + Send>(
        &self,
        payload: T,
    ) -> impl Future<Output = Result<(), IngestError>> + Send;
}

/// Errors encountered while ingesting log entries.
///
/// These allow the webserver to respond with a relevant status code without leaking internal implementation details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IngestError {
    /// Our application errored interally and was unable to recover.
    #[allow(dead_code)] // We haven't had the possibility of internal errors yet.
    Internal,
    /// External storage errored or is unavailable.
    StorageUnavailable,
    /// External storage indicated a rate, quota, or capacity was exceeded. Try backing off.
    StorageExhausted,
    /// External storage timed out.
    StorageTimeout,
}

/// Application service.
#[derive(Debug, Clone)]
pub struct Service {
    pub storage: Storage,
}

impl Ingester for Service {
    /// Parse and dump batch of log entries to log storage.
    async fn ingest<T: Into<ParsedLogs> + Send>(&self, payload: T) -> Result<(), IngestError> {
        let parsed_logs: ParsedLogs = payload.into();
        self.storage.write(parsed_logs).await?;
        Ok(())
    }
    async fn ingest_entry<T: Into<ParsedLog> + Send>(&self, payload: T) -> Result<(), IngestError> {
        let parsed_entry: ParsedLog = payload.into();
        self.storage.write(ParsedLogs(vec![parsed_entry])).await?;
        Ok(())
    }
}

/// Service for testing that always returns Err after ingesting logs.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct TestErrService(pub IngestError);

#[cfg(test)]
impl Ingester for TestErrService {
    /// Ingest logs stream payload and always return an error.
    async fn ingest<T: Into<ParsedLogs> + Send>(&self, _payload: T) -> Result<(), IngestError> {
        Err(self.0)
    }
    async fn ingest_entry<T: Into<ParsedLog> + Send>(
        &self,
        _payload: T,
    ) -> Result<(), IngestError> {
        Err(self.0)
    }
}

/// Service for testing that always returns Ok after ingesting logs.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct TestOkService();

#[cfg(test)]
impl Ingester for TestOkService {
    /// Ingest logs stream payload and always return Ok.
    async fn ingest<T: Into<ParsedLogs> + Send>(&self, _payload: T) -> Result<(), IngestError> {
        Ok(())
    }
    async fn ingest_entry<T: Into<ParsedLog> + Send>(
        &self,
        _payload: T,
    ) -> Result<(), IngestError> {
        Ok(())
    }
}
