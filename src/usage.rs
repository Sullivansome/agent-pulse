//! Numeric provider telemetry, separate from session activity and credentials.
use crate::{model::Provider, store};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Read, path::Path};

pub mod codex;
pub const STALE_MS: u64 = 5 * 60 * 1000;
pub const REFRESH_SECS: u64 = 60;
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TokenScope {
    AccountLifetime,
    LatestContext,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tokens {
    pub total: u64,
    pub scope: TokenScope,
    pub input: Option<u64>,
    pub output: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Window {
    pub bucket: String,
    pub minutes: Option<u64>,
    pub remaining_percent: f64,
    pub resets_at: Option<u64>,
}

impl Window {
    pub fn expired(&self, now: u64) -> bool {
        self.resets_at.is_some_and(|at| now / 1000 >= at)
    }

    pub fn label(&self) -> String {
        let duration = match self.minutes {
            Some(m) if m > 0 && m % 1440 == 0 => format!("{}d", m / 1440),
            Some(m) if m > 0 && m % 60 == 0 => format!("{}h", m / 60),
            Some(m) => format!("{m}m"),
            None => "Window".into(),
        };
        format!("{} · {duration}", self.bucket)
    }

    pub fn reset_label(&self, now: u64) -> String {
        match self.resets_at {
            Some(at) if at <= now / 1000 => "Reset passed · awaiting update".into(),
            Some(at) => {
                let minutes = (at - now / 1000).div_ceil(60);
                if minutes >= 1440 {
                    format!("Resets in {}d {}h", minutes / 1440, minutes % 1440 / 60)
                } else if minutes >= 60 {
                    format!("Resets in {}h {}m", minutes / 60, minutes % 60)
                } else {
                    format!("Resets in {minutes}m")
                }
            }
            None => "Reset time unavailable".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    pub tokens: Option<Tokens>,
    pub windows: Vec<Window>,
    pub observed_ms: u64,
    /// A failed refresh never makes an old measurement current.
    pub refresh_failed: bool,
}

impl Snapshot {
    pub fn stale(&self, now: u64) -> bool {
        self.refresh_failed || now.saturating_sub(self.observed_ms) >= STALE_MS
    }

    pub fn token_label(&self) -> String {
        match &self.tokens {
            Some(tokens) => format!(
                "{} · {} tokens",
                match tokens.scope {
                    TokenScope::AccountLifetime => "Account total",
                    TokenScope::LatestContext => "Latest context",
                },
                compact(tokens.total)
            ),
            None => "Token usage unavailable".into(),
        }
    }

    pub fn freshness(&self, now: u64) -> String {
        if self.observed_ms == 0 {
            return "No usage received".into();
        }
        let age = now.saturating_sub(self.observed_ms) / 60_000;
        if self.refresh_failed {
            format!("Update failed · last data {age}m ago")
        } else if self.stale(now) {
            format!("Stale · updated {age}m ago")
        } else if age == 0 {
            "Updated just now".into()
        } else {
            format!("Updated {age}m ago")
        }
    }
}

pub fn compact(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}K", n as f64 / 1000.0),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1_000_000.0),
        _ => format!("{:.1}B", n as f64 / 1_000_000_000.0),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    pub claude: Snapshot,
    pub codex: Snapshot,
    pub grok: Snapshot,
}

impl Usage {
    pub fn get(&self, provider: Provider) -> &Snapshot {
        match provider {
            Provider::Claude => &self.claude,
            Provider::Codex => &self.codex,
            Provider::Grok => &self.grok,
        }
    }
}

fn remaining(value: &Value) -> Option<f64> {
    let used = value.as_f64()?;
    (used.is_finite() && used >= 0.0).then(|| (100.0 - used).clamp(0.0, 100.0))
}

pub fn claude(value: &Value, now: u64) -> Snapshot {
    let input = value["context_window"]["total_input_tokens"].as_u64();
    let output = value["context_window"]["total_output_tokens"].as_u64();
    let tokens = input.zip(output).and_then(|(input, output)| {
        Some(Tokens {
            total: input.checked_add(output)?,
            scope: TokenScope::LatestContext,
            input: Some(input),
            output: Some(output),
        })
    });
    let windows = [
        ("five_hour", Some(300)),
        ("seven_day", Some(10080)),
        ("spend_limit", None),
    ]
    .into_iter()
    .filter_map(|(key, minutes)| {
        let window = &value["rate_limits"][key];
        Some(Window {
            bucket: if key == "spend_limit" {
                "Spend"
            } else {
                "Plan"
            }
            .into(),
            minutes,
            remaining_percent: remaining(&window["used_percentage"])?,
            resets_at: window["resets_at"].as_u64(),
        })
    })
    .collect();
    Snapshot {
        tokens,
        windows,
        observed_ms: now,
        refresh_failed: false,
    }
}

/// The map is authoritative when present, including an empty map. Never sum
/// account-wide buckets or count the legacy copy a second time.
pub fn codex(limits: &Value, tokens: &Value, now: u64) -> Snapshot {
    let mut windows = Vec::new();
    let mut add_bucket = |key: &str, bucket: &Value| {
        for kind in ["primary", "secondary"] {
            let window = &bucket[kind];
            if let Some(remaining_percent) = remaining(&window["usedPercent"]) {
                windows.push(Window {
                    bucket: crate::model::clean(bucket["limitName"].as_str().unwrap_or(key), 40),
                    minutes: window["windowDurationMins"].as_u64(),
                    remaining_percent,
                    resets_at: window["resetsAt"].as_u64(),
                });
            }
        }
    };
    if let Some(map) = limits["rateLimitsByLimitId"].as_object() {
        // Show the main coding allowance before any additional model buckets.
        if let Some(bucket) = map.get("codex") {
            add_bucket("Codex", bucket);
        }
        for (id, bucket) in map.iter().filter(|(id, _)| id.as_str() != "codex").take(31) {
            add_bucket(id, bucket);
        }
    } else {
        let bucket = &limits["rateLimits"];
        add_bucket(bucket["limitId"].as_str().unwrap_or("Codex"), bucket);
    }
    Snapshot {
        tokens: tokens["summary"]["lifetimeTokens"]
            .as_u64()
            .map(|total| Tokens {
                total,
                scope: TokenScope::AccountLifetime,
                input: None,
                output: None,
            }),
        windows,
        observed_ms: now,
        refresh_failed: false,
    }
}

pub fn load(dir: &Path) -> Result<Usage> {
    let file = match std::fs::File::open(dir.join("usage.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Usage::default()),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "usage store exceeds size limit"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn record(dir: &Path, provider: Provider, snapshot: Option<Snapshot>) -> Result<()> {
    let _lock = store::lock(dir)?;
    let mut usage = load(dir)?;
    let current = match provider {
        Provider::Claude => &mut usage.claude,
        Provider::Codex => &mut usage.codex,
        Provider::Grok => &mut usage.grok,
    };
    if let Some(snapshot) = snapshot {
        if snapshot.observed_ms >= current.observed_ms {
            *current = snapshot;
        }
    } else {
        current.refresh_failed = true;
    }
    store::atomic_write(&dir.join("usage.json"), &serde_json::to_vec(&usage)?)
}
