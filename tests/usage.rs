#[cfg(unix)]
use island_plugin_agent_pulse::setup;
use island_plugin_agent_pulse::{
    model::Provider,
    render::{self, Action, Page, Ui},
    usage::{self, TokenScope},
};
use serde_json::json;
#[cfg(unix)]
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn limits() -> serde_json::Value {
    json!({"rateLimits": {"primary":{"usedPercent":99}}, "rateLimitsByLimitId": {
        "codex": {"primary":{"usedPercent":25.5,"windowDurationMins":300,"resetsAt":1000},
                  "secondary":{"usedPercent":100,"windowDurationMins":10080,"resetsAt":2000}},
        "extra": {"limitName":"Model", "primary":{"usedPercent":120,"windowDurationMins":60}}
    }})
}

#[test]
fn account_buckets_are_independent_and_legacy_copy_is_not_counted() {
    let snapshot = usage::codex(
        &limits(),
        &json!({"summary":{"lifetimeTokens":1234567}}),
        100,
    );
    assert_eq!(snapshot.windows.len(), 3);
    assert_eq!(snapshot.windows[0].remaining_percent, 74.5);
    assert_eq!(snapshot.windows[1].remaining_percent, 0.0);
    assert_eq!(snapshot.windows[2].remaining_percent, 0.0);
    assert_eq!(snapshot.windows[0].label(), "Codex · 5h");
    assert_eq!(snapshot.windows[1].label(), "Codex · 7d");
    assert_eq!(snapshot.tokens.unwrap().scope, TokenScope::AccountLifetime);
    assert!(
        usage::codex(
            &json!({"rateLimitsByLimitId":{},"rateLimits":{"primary":{"usedPercent":1}}}),
            &json!({}),
            100
        )
        .windows
        .is_empty()
    );
}

#[test]
fn missing_invalid_and_zero_measurements_are_distinct() {
    let snapshot = usage::codex(
        &json!({"rateLimits":{"primary":{"usedPercent":0},"secondary":{"usedPercent":-1}}}),
        &json!({"summary":{"lifetimeTokens":0}}),
        100,
    );
    assert_eq!(snapshot.windows.len(), 1);
    assert_eq!(snapshot.windows[0].remaining_percent, 100.0);
    assert_eq!(snapshot.tokens.unwrap().total, 0);
    let missing = usage::codex(
        &json!({"rateLimits":{"primary":{"usedPercent":null}}}),
        &json!({"summary":{"lifetimeTokens":null}}),
        100,
    );
    assert!(missing.windows.is_empty());
    assert!(missing.tokens.is_none());
    assert!(missing.token_label().contains("unavailable"));
}

#[test]
fn claude_context_does_not_masquerade_as_account_or_session_total() {
    let snapshot = usage::claude(
        &json!({
            "context_window":{"total_input_tokens":15500,"total_output_tokens":1200,"remaining_percentage":92},
            "rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1000},"seven_day":{"used_percentage":41.2,"resets_at":2000}}
        }),
        100,
    );
    let tokens = snapshot.tokens.as_ref().unwrap();
    assert_eq!(tokens.total, 16700);
    assert_eq!(tokens.scope, TokenScope::LatestContext);
    assert!(snapshot.token_label().starts_with("Latest context"));
    assert_eq!(snapshot.windows[0].remaining_percent, 76.5);
    assert_eq!(snapshot.windows[1].remaining_percent, 58.8);
    assert!(
        usage::claude(&json!({"context_window":{"remaining_percentage":90}}), 100)
            .windows
            .is_empty()
    );
}

#[test]
fn stale_and_expired_windows_never_imply_refilled_allowance() {
    let snapshot = usage::codex(&limits(), &json!({}), 100);
    let window = &snapshot.windows[0];
    assert!(!window.expired(999_999));
    assert!(window.expired(1_000_000));
    assert!(window.reset_label(1_000_000).contains("awaiting update"));
    assert_eq!(window.remaining_percent, 74.5);
    assert!(snapshot.stale(usage::STALE_MS + 100));
    assert!(
        snapshot
            .freshness(usage::STALE_MS + 100)
            .starts_with("Stale")
    );
}

#[test]
fn usage_store_preserves_other_providers_and_ignores_older_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let snapshot = usage::codex(&limits(), &json!({}), 200);
    usage::record(temp.path(), Provider::Codex, Some(snapshot.clone())).unwrap();
    usage::record(
        temp.path(),
        Provider::Claude,
        Some(usage::claude(&json!({}), 300)),
    )
    .unwrap();
    usage::record(
        temp.path(),
        Provider::Codex,
        Some(usage::codex(&json!({}), &json!({}), 100)),
    )
    .unwrap();
    assert_eq!(usage::load(temp.path()).unwrap().codex, snapshot);
    usage::record(temp.path(), Provider::Codex, None).unwrap();
    let state = usage::load(temp.path()).unwrap();
    assert!(state.codex.refresh_failed);
    assert_eq!(state.codex.observed_ms, 200);
    assert_eq!(state.codex.windows, snapshot.windows);
    assert_eq!(state.claude.observed_ms, 300);
    assert!(!temp.path().join("sessions.json").exists());
}

#[test]
#[cfg(unix)]
fn statusline_preserves_output_input_settings_and_user_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data with 'quotes'");
    let path = temp.path().join(".claude/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = json!({"statusLine":{"type":"command","command":"cat","padding":3},"hooks":{}});
    std::fs::write(&path, original.to_string()).unwrap();
    let binary = std::path::Path::new(env!("CARGO_BIN_EXE_island-plugin-agent-pulse"));
    setup::configure(
        temp.path(),
        &data,
        binary,
        &[Provider::Claude],
        false,
        false,
    )
    .unwrap();
    assert!(
        setup::configure(
            temp.path(),
            &data,
            binary,
            &[Provider::Claude],
            false,
            false
        )
        .unwrap()
        .is_empty()
    );
    let config = setup::read_config(&path).unwrap();
    assert_eq!(config["statusLine"]["padding"], 3);
    assert!(setup::statusline_installed(&config, &path, &data));
    let mut old_install = config.clone();
    old_install.as_object_mut().unwrap().remove("statusLine");
    std::fs::write(&path, old_install.to_string()).unwrap();
    assert_eq!(
        island_plugin_agent_pulse::connections::inspect(temp.path(), &data, false)[0],
        island_plugin_agent_pulse::connections::Installation::Incomplete
    );
    std::fs::write(&path, config.to_string()).unwrap();
    let body = json!({"session_id":"secret-session", "cwd":"/private/project", "transcript_path":"/do/not/read",
        "context_window":{"total_input_tokens":21,"total_output_tokens":9},
        "rate_limits":{"five_hour":{"used_percentage":20}}}).to_string();
    let mut child = Command::new("sh")
        .args(["-c", config["statusLine"]["command"].as_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, body.as_bytes());
    let stored = std::fs::read_to_string(data.join("usage.json")).unwrap();
    assert!(!stored.contains("secret-session"));
    assert!(!stored.contains("private/project"));
    assert!(!stored.contains("transcript"));
    assert_eq!(usage::load(&data).unwrap().claude.tokens.unwrap().total, 30);
    setup::configure(temp.path(), &data, binary, &[Provider::Claude], true, false).unwrap();
    assert_eq!(setup::read_config(&path).unwrap(), original);
    setup::configure(
        temp.path(),
        &data,
        binary,
        &[Provider::Claude],
        false,
        false,
    )
    .unwrap();
    let mut user_edit = setup::read_config(&path).unwrap();
    user_edit["statusLine"]["command"] = json!("echo new-user-choice");
    std::fs::write(&path, user_edit.to_string()).unwrap();
    setup::configure(temp.path(), &data, binary, &[Provider::Claude], true, false).unwrap();
    assert_eq!(
        setup::read_config(&path).unwrap()["statusLine"]["command"],
        "echo new-user-choice"
    );
}

#[test]
fn usage_panel_keeps_all_buckets_reachable_and_renders_at_each_scale() {
    use island_design::agent_pulse as t;
    let mut ui = Ui {
        page: Page::Usage,
        usage_provider: 1,
        ..Ui::default()
    };
    ui.usage.codex = usage::codex(
        &limits(),
        &json!({"summary":{"lifetimeTokens":3456789_u64}}),
        100,
    );
    assert_eq!(render::preferred_height(0, Page::Usage), t::SETTINGS_HEIGHT);
    assert!(render::actions(&[], &ui).contains(&Action::UsageNext));
    assert_eq!(
        render::hit(
            t::WIDTH,
            t::SETTINGS_HEIGHT,
            &[],
            &ui,
            280.0,
            t::CONNECTION_ACTION_Y + 10.0
        ),
        Some(Action::UsageNext)
    );
    for scale in [1.0, 2.0, 3.0] {
        for page in [0, 1, 100] {
            ui.usage_page = page;
            render::Renderer::new()
                .frame(t::WIDTH, t::SETTINGS_HEIGHT, scale, &[], &ui, 100)
                .validate()
                .unwrap();
        }
    }
    assert_eq!(
        render::hit(340, 132, &[], &Ui::default(), 260.0, 12.0),
        Some(Action::Usage)
    );
    assert_eq!(
        render::hit(340, 248, &[], &ui, 150.0, 45.0),
        Some(Action::UsageProvider(1))
    );
}

#[test]
#[cfg(unix)]
fn codex_client_only_requests_read_only_usage_and_handles_out_of_order_replies() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = Command::new("sh");
    command.args(["-c", r#"
        read -r init
        printf '%s\n' "$init" > requests.jsonl
        printf '%s\n' '{"id":1,"result":{}}'
        read -r ready; read -r limits; read -r tokens
        printf '%s\n' "$ready" "$limits" "$tokens" >> requests.jsonl
        printf '%s\n' '{"method":"account/updated","params":{}}'
        printf '%s\n' '{"id":3,"result":{"summary":{"lifetimeTokens":123}}}'
        printf '%s\n' '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":20,"windowDurationMins":300}}}}'
    "#]);
    let state = usage::codex::read_command(command, temp.path(), Duration::from_secs(2)).unwrap();
    assert_eq!(state.tokens.unwrap().total, 123);
    assert_eq!(state.windows[0].remaining_percent, 80.0);
    let requests = std::fs::read_to_string(temp.path().join("requests.jsonl")).unwrap();
    let methods: Vec<_> = requests
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["method"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "account/rateLimits/read",
            "account/usage/read"
        ]
    );
}

#[test]
#[cfg(unix)]
fn older_codex_without_token_endpoint_still_reports_plan_limits() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = Command::new("sh");
    command.args([
        "-c",
        r#"
        read -r init
        printf '%s\n' '{"id":1,"result":{}}'
        read -r ready; read -r limits; read -r tokens
        printf '%s\n' '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":42}}}}'
        printf '%s\n' '{"id":3,"error":{"code":-32601,"message":"unsupported"}}'
    "#,
    ]);
    let state = usage::codex::read_command(command, temp.path(), Duration::from_secs(2)).unwrap();
    assert_eq!(state.windows[0].remaining_percent, 58.0);
    assert!(state.tokens.is_none());
}

#[test]
#[cfg(unix)]
fn stalled_codex_is_timed_out_and_reaped() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = Command::new("sh");
    command.args(["-c", "echo $$ > pid; read -r first; read -r blocked"]);
    let start = Instant::now();
    assert!(usage::codex::read_command(command, temp.path(), Duration::from_millis(200)).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    let pid: i32 = std::fs::read_to_string(temp.path().join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "collector must not leave a child running"
    );
}
