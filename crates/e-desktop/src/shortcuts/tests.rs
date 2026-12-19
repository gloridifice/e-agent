use super::*;

#[test]
fn edits_survive_restart_and_only_change_desktop_fields() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("key_mapping.toml");
    let original =
        "# shared\n[global]\ntoggle_preview = 'f3' # common\n[tui.message]\npaste = 'f9'\n";
    fs::write(&path, original)?;
    let open = || Shortcuts::new(Some(path.clone()));
    let mut keys = open();
    let field = (Scope::Global, Action::TogglePreview);
    assert_eq!(keys.hint(field.1), "F3");
    let add = Capture {
        field,
        replace: None,
    };
    for reserved in ["x", "ctrl-v", "alt-f4"] {
        assert!(
            keys.record(add, Chord::parse(reserved, Platform::current()).unwrap())
                .is_err()
        );
    }
    keys.record(add, Chord::parse("alt-minus", Platform::current()).unwrap())?;
    keys.stage((Scope::MessageWorking, Action::SendAfterTurn), Some(&[]))?;
    assert_eq!(keys.hint(field.1), "F3");
    assert_eq!(fs::read_to_string(&path)?, original);
    keys.write_request()?.save()?;
    let text = fs::read_to_string(&path)?;
    assert!(text.starts_with(original), "{text}");
    let tui = KeyMapping::from_user_toml(&text).unwrap();
    assert_eq!(tui.label(Scope::Message, Action::Paste), "F9");
    assert_eq!(tui.label(field.0, field.1), "F3");
    let mut keys = open();
    let expected = if cfg!(target_os = "macos") {
        "F3 / ⌥-"
    } else {
        "F3 / Alt+-"
    };
    assert_eq!(keys.hint(field.1), expected);
    assert!(
        keys.active
            .bindings(Scope::MessageWorking, Action::SendAfterTurn)
            .is_empty()
    );
    keys.stage(field, None)?;
    keys.write_request()?.save()?;
    assert_eq!(open().hint(field.1), "F3");
    assert!(fs::read_to_string(&path)?.starts_with(original));
    Ok(())
}

#[test]
fn stale_writers_and_failed_reload_leave_working_bindings_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("key_mapping.toml");
    fs::write(&path, "[desktop.global]\nprint_help='f7'\n")?;
    let mut keys = Shortcuts::new(Some(path.clone()));
    keys.stage((Scope::Global, Action::PrintHelp), Some(&[]))?;
    let pending = keys.write_request()?;
    fs::write(&path, "[invalid]")?;
    assert!(pending.save().is_err());
    assert!(keys.reload().is_err());
    assert_eq!(keys.hint(Action::PrintHelp), "F7");
    assert!(keys.dirty());
    assert_eq!(fs::read_to_string(&path)?, "[invalid]");
    assert_eq!(
        Shortcuts::new(Some(path.clone())).hint(Action::PrintHelp),
        "F1"
    );
    fs::remove_file(&path)?;
    keys.reload()?;
    assert_eq!(keys.hint(Action::PrintHelp), "F1");
    Ok(())
}
