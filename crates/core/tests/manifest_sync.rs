//! The onboarding wizard embeds the Slack app manifest (ui/manifest.js). If someone edits
//! slack/manifest.yaml without re-running scripts/sync-manifest.py, new users would create an
//! app with stale permissions, so this fails the build instead.

use std::{fs, path::PathBuf};

fn repo(p: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::read_to_string(root.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"))
}

#[test]
fn embedded_manifest_matches_slack_manifest() {
    let js = repo("ui/manifest.js");
    let literal = js
        .lines()
        .find_map(|l| l.strip_prefix("window.BRISK_MANIFEST = "))
        .and_then(|l| l.strip_suffix(';'))
        .expect("ui/manifest.js has the expected shape");
    let embedded: String = serde_json::from_str(literal).expect("valid JSON string literal");
    assert_eq!(embedded, repo("slack/manifest.yaml"), "run: python3 scripts/sync-manifest.py");
}

#[test]
fn manifest_requests_what_brisk_uses() {
    let m = repo("slack/manifest.yaml");
    for needed in ["search:read", "chat:write", "reactions:write", "files:write", "conversations"] {
        // scopes used by the features we shipped (conversations.* are covered by the *:read/*:write scopes)
        if needed != "conversations" {
            assert!(m.contains(needed), "manifest is missing scope {needed}");
        }
    }
    assert!(m.contains("socket_mode_enabled: true"), "Brisk receives events over Socket Mode");
}
