use super::DebugStoreError;

pub(crate) fn quote_fts_literal(query: &str) -> String {
    format!("\"{}\"", query.replace('"', "\"\""))
}

pub(crate) fn delete_count(count: usize, column: &'static str) -> Result<u64, DebugStoreError> {
    u64::try_from(count).map_err(|_| DebugStoreError::IntegerOverflow(column))
}
