//! Discord's per-route buckets and any global retry delay.

use std::collections::HashMap;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use reqwest::Method;
use reqwest::header::HeaderMap;

#[derive(Debug, Default)]
pub(super) struct Limits(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    global: Option<Instant>,
    routes: HashMap<String, String>,
    resets: HashMap<String, Instant>,
}

impl Limits {
    pub(super) fn wait(&self, method: &Method, path: &str) {
        loop {
            let delay = {
                let state = self.0.lock().expect("rate-limit mutex");
                let route = route(method, path);
                let bucket = state.routes.get(&route).unwrap_or(&route);
                state
                    .global
                    .into_iter()
                    .chain(state.resets.get(bucket).copied())
                    .max()
                    .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            };
            let Some(delay) = delay.filter(|delay| !delay.is_zero()) else {
                break;
            };
            thread::sleep(delay);
        }
    }

    pub(super) fn observe(&self, method: &Method, path: &str, headers: &HeaderMap) {
        let route = route(method, path);
        let mut state = self.0.lock().expect("rate-limit mutex");
        if let Some(value) = header(headers, "x-ratelimit-bucket") {
            let bucket = format!("{}:{value}", major(path));
            if let Some(previous) = state.resets.remove(&route) {
                extend(&mut state.resets, &bucket, previous);
            }
            state.routes.insert(route.clone(), bucket);
        }
        if header(headers, "x-ratelimit-remaining") == Some("0")
            && let Some(delay) = header(headers, "x-ratelimit-reset-after")
                .and_then(|value| value.parse::<f64>().ok())
                .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
            && let Some(deadline) = Instant::now().checked_add(delay)
        {
            let bucket = state.routes.get(&route).cloned().unwrap_or(route);
            extend(&mut state.resets, &bucket, deadline);
        }
    }

    pub(super) fn defer(&self, method: &Method, path: &str, delay: Duration, global: bool) {
        let Some(deadline) = Instant::now().checked_add(delay) else {
            return;
        };
        let mut state = self.0.lock().expect("rate-limit mutex");
        if global {
            state.global = Some(
                state
                    .global
                    .map_or(deadline, |existing| existing.max(deadline)),
            );
        } else {
            let route = route(method, path);
            let bucket = state.routes.get(&route).cloned().unwrap_or(route);
            extend(&mut state.resets, &bucket, deadline);
        }
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn major(path: &str) -> &str {
    match path.trim_start_matches('/').split('/').next() {
        Some("channels" | "guilds" | "webhooks") => path.split('/').nth(2).unwrap_or(""),
        _ => "",
    }
}

/// Names a route without IDs, and without a webhook's token, which is a secret.
fn route(method: &Method, path: &str) -> String {
    let prefix = major(path);
    let token = if path.starts_with("/webhooks/") {
        path.split('/').nth(3)
    } else {
        None
    };
    let path = path.split('?').next().unwrap_or(path);
    let normalized = path
        .split('/')
        .map(|part| {
            if part != prefix && !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()) {
                ":id"
            } else if Some(part) == token {
                ":token"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    format!("{method}:{normalized}")
}

fn extend(resets: &mut HashMap<String, Instant>, bucket: &str, deadline: Instant) {
    let previous = resets.entry(bucket.to_owned()).or_insert(deadline);
    *previous = (*previous).max(deadline);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webhook_token_is_never_kept() {
        let limits = Limits::default();
        let path = "/webhooks/15/Secret-token_1/messages/20";
        let mut headers = HeaderMap::new();
        limits.defer(&Method::PATCH, path, Duration::ZERO, false);
        for (name, value) in [
            ("x-ratelimit-bucket", "bucket"),
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset-after", "0"),
        ] {
            headers.insert(name, value.parse().unwrap());
            limits.observe(&Method::PATCH, path, &headers);
        }
        let kept = format!("{limits:?}");
        assert!(kept.contains(":token/messages/:id"));
        assert!(!kept.contains("Secret"));
    }
}
