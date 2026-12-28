//! Logic on persisting log entries to a Google Cloud Pub/Sub topic as a buffer before parsing.

use axum::body::Bytes;
use google_cloud_pubsub::client::Publisher;
use google_cloud_pubsub::model::Message;
use tracing::{error, info};

use crate::{
    auth0::Auth0RequestJsonArray,
    service::{PersistError, Persister},
};

/// Service to publish log entries to an existing Google Cloud Pub/Sub topic.
#[derive(Debug, Clone)]
pub struct PubSubService {
    pub client: Publisher,
}

impl Persister for PubSubService {
    async fn persist(&self, log_entries: Auth0RequestJsonArray) -> Result<(), PersistError> {
        let n = log_entries.0.len();

        // Publish log entries in the same batch they arrived in.
        let entries_bytes_result = Bytes::try_from(log_entries);
        let entries_bytes = match entries_bytes_result {
            Ok(b) => b,
            Err(e) => {
                // I don't think this should ever happen because it's from a string but just in case...
                // In theory could happen if Serialize for the log entries type fails, or if it contains a map with non-string keys.
                // Note we're also responding as though it's an internal error as this likely should have been caught when we first parsed the request.
                error!("error" = ?e, "error serializing log entries into bytes for publication");
                return Err(PersistError::Internal);
            }
        };

        let message = Message::new().set_data(entries_bytes);
        let publish_result = self.client.publish(message).await;
        match publish_result {
            Ok(_) => {
                info!(n_entries = n, "published");
                Ok(())
            }
            Err(e) => {
                // Doesn't feel like the error types here are all the ways this could fail... https://docs.rs/google-cloud-pubsub/latest/google_cloud_pubsub/error/enum.PublishError.html
                // Let's do what we can...
                error!("error" = ?e, "error publishing log entries message");
                Err(PersistError::StorageUnavailable)
            }
        }
    }
}
