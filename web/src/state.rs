use crate::analytics::{session::Session, visit::Visit};
use crate::prefetch::PrefetchedCollections;
use tokio::sync::mpsc::Sender;
use uaparser::UserAgentParser;

#[derive(Debug, Clone)]
pub struct AppState {
    pub api_host: String,
    pub prefetched: PrefetchedCollections,
    pub ua_parser: UserAgentParser,
    pub analytics_sender: Sender<(Session, Visit)>,
}
