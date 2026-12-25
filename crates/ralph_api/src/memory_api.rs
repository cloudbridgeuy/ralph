use crate::memory::json::{entries_body, root_body, store_name, threads_body, zoom_body};
use crate::memory::query::{parse_query, segment_key, MemoryQuery, QueryError, Scope};
use crate::route::{error, json_ok, ApiConfig, ApiRequest, ApiResponse};
use ralph_core::chat_memory::{page, root_view, zoom_view};
use ralph_server::chat::memory::{list_threads, peek, thread_exists, Peek, ThreadInfo};
use ralph_server::chat::thread::thread_dir;
use std::path::{Path, PathBuf};

const TOKEN_KEY: &str = "token";

fn not_found() -> ApiResponse {
    error(404, "not found")
}

fn unavailable() -> ApiResponse {
    error(500, "memory unavailable")
}

fn tree_response(query: &MemoryQuery, data: &Peek) -> ApiResponse {
    let Some(node) = query.node else {
        let nodes = root_view(data.entries.len(), &data.tree);
        return json_ok(root_body(&query.thread, &data.entries, &nodes, &data.tree));
    };
    match zoom_view(&data.entries, &data.tree, node) {
        Ok(view) => json_ok(zoom_body(
            &query.thread,
            &view,
            data.entries.len(),
            &data.tree,
        )),
        Err(_) => not_found(),
    }
}

fn entries_response(query: &MemoryQuery, data: &Peek) -> ApiResponse {
    if query.node.is_some() {
        return error(400, QueryError::UnknownKey.message());
    }
    let chosen = page(&data.entries, query.after, query.limit);
    json_ok(entries_body(&query.thread, data.entries.len(), &chosen))
}

fn threads_response(store: &Path, threads: &[ThreadInfo]) -> ApiResponse {
    json_ok(threads_body(&store_name(store), threads))
}

pub(crate) fn check_token_keys(raw: &str) -> Result<(), QueryError> {
    for segment in raw.split('&').filter(|segment| !segment.is_empty()) {
        if segment_key(segment)? != TOKEN_KEY {
            return Err(QueryError::UnknownKey);
        }
    }
    Ok(())
}

fn scope_dir(main: &Path, scope: &Scope) -> Option<PathBuf> {
    match scope {
        Scope::Main => Some(main.to_path_buf()),
        Scope::Thread(name) => thread_exists(main, name).then(|| thread_dir(main, name)),
    }
}

fn read_scope(
    request: &ApiRequest,
    config: &ApiConfig,
    render: fn(&MemoryQuery, &Peek) -> ApiResponse,
) -> ApiResponse {
    let query = match parse_query(&request.query) {
        Ok(query) => query,
        Err(failure) => return error(400, failure.message()),
    };
    let Some(dir) = scope_dir(&config.store, &query.thread) else {
        return not_found();
    };
    match peek(&dir) {
        Ok(data) => render(&query, &data),
        Err(_) => unavailable(),
    }
}

pub(crate) fn memory(request: &ApiRequest, config: &ApiConfig) -> ApiResponse {
    read_scope(request, config, tree_response)
}

pub(crate) fn entries(request: &ApiRequest, config: &ApiConfig) -> ApiResponse {
    read_scope(request, config, entries_response)
}

pub(crate) fn threads(request: &ApiRequest, config: &ApiConfig) -> ApiResponse {
    if let Err(failure) = check_token_keys(&request.query) {
        return error(400, failure.message());
    }
    match list_threads(&config.store) {
        Ok(found) => threads_response(&config.store, &found),
        Err(_) => unavailable(),
    }
}
