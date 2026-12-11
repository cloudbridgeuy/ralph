use super::*;
use ralph_core::chat_backend::MemoryHarness;
use ralph_core::worker::{AgyLaunchMode, AgyMode};

#[test]
fn every_agy_mode_parses_from_its_own_name_only() {
    for (text, mode) in [
        ("default", AgyMode::Default),
        ("accept-edits", AgyMode::AcceptEdits),
        ("auto", AgyMode::Auto),
        ("plan", AgyMode::Plan),
    ] {
        assert_eq!(mode.as_str(), text);
        assert_eq!(text.parse(), Ok(mode));
    }
    for bad in [
        "",
        "Auto",
        "acceptEdits",
        "bypassPermissions",
        "yolo",
        "auto ",
    ] {
        let error = bad.parse::<AgyMode>().unwrap_err().to_string();
        assert!(error.contains("accept-edits"), "{bad}: {error}");
    }
}

#[test]
fn agy_chat_permission_mode_precedence_and_unknown_error_sources() {
    let mut config = AppConfig::new();
    config.chat.agy.permission_mode = Some("plan".into());
    assert_eq!(
        config
            .chat_agy_permission_mode(Some("default"), Some("accept-edits"))
            .unwrap(),
        AgyMode::Default
    );
    assert_eq!(
        config
            .chat_agy_permission_mode(None, Some("accept-edits"))
            .unwrap(),
        AgyMode::AcceptEdits
    );
    assert_eq!(
        config.chat_agy_permission_mode(None, Some("")).unwrap(),
        AgyMode::Plan
    );
    assert_eq!(
        config.chat_agy_permission_mode(None, None).unwrap(),
        AgyMode::Plan
    );
    assert_eq!(
        AppConfig::new()
            .chat_agy_permission_mode(None, None)
            .unwrap(),
        AgyMode::Auto
    );

    let mut bad_cfg = AppConfig::new();
    bad_cfg.chat.agy.permission_mode = Some("yolo".into());
    let unset = AppConfig::new();
    for (result, origin) in [
        (
            bad_cfg.chat_agy_permission_mode(None, None),
            "chat.agy.permission_mode",
        ),
        (
            unset.chat_agy_permission_mode(Some("acceptEdits"), None),
            "--permission-mode",
        ),
        (
            unset.chat_agy_permission_mode(None, Some("Plan")),
            "RALPH_CHAT_PERMISSION_MODE",
        ),
    ] {
        let message = result.unwrap_err().to_string();
        assert!(message.starts_with(&format!("{origin}: ")), "{message}");
        assert!(message.contains("accept-edits"), "{message}");
    }
}

#[test]
fn active_chat_permission_mode_dispatches_by_harness() {
    let claude = AppConfig::new();
    assert_eq!(claude.chat.harness_kind(), MemoryHarness::Claude);
    assert_eq!(
        claude
            .active_chat_permission_mode(Some("acceptEdits"), None)
            .unwrap(),
        ChatPermissionMode::Claude(ClaudeMode::AcceptEdits)
    );
    assert!(claude
        .active_chat_permission_mode(Some("accept-edits"), None)
        .is_err());

    let agy: AppConfig = toml::from_str("[chat]\nharness = 'agy'\n").unwrap();
    assert_eq!(agy.chat.harness_kind(), MemoryHarness::Agy);
    assert_eq!(
        agy.active_chat_permission_mode(None, None).unwrap(),
        ChatPermissionMode::Agy(AgyLaunchMode::Interactive(AgyMode::Auto))
    );
    assert_eq!(
        agy.active_chat_permission_mode(Some("accept-edits"), None)
            .unwrap(),
        ChatPermissionMode::Agy(AgyLaunchMode::Interactive(AgyMode::AcceptEdits))
    );
    assert!(agy
        .active_chat_permission_mode(Some("acceptEdits"), None)
        .is_err());
}

#[test]
fn chat_agy_launch_uses_yolo_from_chat_permissions_unless_flag_or_env() {
    let yolo: AppConfig = toml::from_str(
        "[chat]\nharness = 'agy'\npermissions = 'yolo'\n[chat.agy]\npermission_mode = 'auto'\n",
    )
    .unwrap();
    assert_eq!(
        yolo.chat_agy_launch(None, None).unwrap(),
        AgyLaunchMode::Yolo
    );
    assert_eq!(
        yolo.chat_agy_launch(None, Some("")).unwrap(),
        AgyLaunchMode::Yolo
    );
    assert_eq!(
        yolo.active_chat_permission_mode(None, None).unwrap(),
        ChatPermissionMode::Agy(AgyLaunchMode::Yolo)
    );
    assert_eq!(
        yolo.chat_agy_launch(Some("plan"), None).unwrap(),
        AgyLaunchMode::Interactive(AgyMode::Plan)
    );
    assert_eq!(
        yolo.chat_agy_launch(None, Some("default")).unwrap(),
        AgyLaunchMode::Interactive(AgyMode::Default)
    );
    let bad_mode: AppConfig = toml::from_str(
        "[chat]\nharness = 'agy'\npermissions = 'yolo'\n[chat.agy]\npermission_mode = 'bogus'\n",
    )
    .unwrap();
    assert!(bad_mode.chat_agy_launch(None, None).is_err());
    let ask: AppConfig = toml::from_str(
        "[chat]\nharness = 'agy'\npermissions = 'ask'\n[chat.agy]\npermission_mode = 'plan'\n",
    )
    .unwrap();
    assert_eq!(
        ask.chat_agy_launch(None, None).unwrap(),
        AgyLaunchMode::Interactive(AgyMode::Plan)
    );
}
