use speedwave_harness_protocol::{HistoryMessage, MAX_HISTORY_MESSAGES, MAX_LINE_BYTES};

const CHUNK_BUDGET_BYTES: usize = MAX_LINE_BYTES / 2;

pub(crate) fn history_chunks(messages: Vec<HistoryMessage>) -> Vec<Vec<HistoryMessage>> {
    let mut chunks: Vec<Vec<HistoryMessage>> = Vec::new();
    let mut current: Vec<HistoryMessage> = Vec::new();
    let mut current_bytes = 0usize;
    for message in messages {
        let size = serde_json::to_string(&message).map_or(usize::MAX, |s| s.len());
        if size > CHUNK_BUDGET_BYTES {
            log::warn!("dropped a history message of {size} bytes, it does not fit one line");
        } else {
            let full = current.len() >= MAX_HISTORY_MESSAGES
                || current_bytes.saturating_add(size) > CHUNK_BUDGET_BYTES;
            if full {
                chunks.push(std::mem::take(&mut current));
                current_bytes = 0;
            }
            current_bytes += size;
            current.push(message);
        }
    }
    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }
    chunks
}
