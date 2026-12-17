use super::*;
fn p(url: &str) -> Provider {
    Provider {
        id: 0,
        name: "Skyfade".into(),
        kind: Kind::Custom,
        endpoint: url.into(),
        model: String::new(),
    }
}
#[test]
fn exact_canonical_vault_binding() {
    let a = p("https://example.com/v1");
    let s = SavedConnection::new(clean(a.clone(), None).unwrap()).unwrap();
    let mut b = a.clone();
    b.model = "fixture/vision".into();
    let renamed = SavedConnection {
        provider: b,
        namespace: s.namespace.clone(),
    };
    assert_eq!(s.account(), renamed.account());
    assert_ne!(
        s.account(),
        SavedConnection::new(a.clone()).unwrap().account()
    );
    assert!(!same_destination(&a, &p("https://example.com/other")));
    assert!(!same_destination(&a, &p("https://example.net/v1")));
    assert!(same_destination(&a, &p("https://example.com/v1/")));
}

#[test]
fn incomplete_model_allowed_for_catalog_and_secret_not_in_metadata() {
    let key = "test_fixture_KEY-123";
    let mut a = p("https://example.com/v1");
    assert!(clean(a.clone(), Some(key)).unwrap().model.is_empty());
    a.model = key.into();
    assert!(clean(a, Some(key)).is_err());
    assert!(
        SavedConnection::from_value(json!({"version":1,"kind":"custom",
          "namespace":"a".repeat(64),"endpoint":"https://example.com/v1","model":"","key":key}))
        .is_none()
    );
}

use crate::keyring::Error;
const TOKEN: &str = "Fixture_Key-A0B123";
const OTHER: &str = "Fixture_Key-C0D123";
const URL: &str = "https://api.example.com/v1";

fn new_client() -> (Context, Pilot) {
    let ctx = Context::default();
    crate::ui::init_agent_test_fonts(&ctx);
    let mut client = Pilot::with_context(&ctx, 0);
    client.page = Page::Settings;
    client.reduced = true;
    client.api_mode(&ctx, true);
    client.provider = p(URL);
    client.api.backend.0.lock().unwrap().catalog = vec![
        "alpha/vision-a".into(),
        "beta/vision-b".into(),
        "other/text".into(),
    ];
    (ctx, client)
}

fn settle(ctx: &Context, app: &mut Pilot) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.api.busy() || app.api.fetching() {
        assert!(Instant::now() < deadline, "test worker stalled");
        app.poll_api(ctx);
        if app.api.busy() || app.api.fetching() {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn save(ctx: &Context, app: &mut Pilot, key: &str) {
    app.api.input.push_str(key);
    app.save_api_key(ctx);
    settle(ctx, app);
}

#[test]
fn discovery_never_auto_selects_or_sends_task_text_and_persists_manual_choice() {
    let (ctx, mut a) = new_client();
    a.goal = "A private draft".into();
    a.provider.model = "not-in-list/manual".into();
    save(&ctx, &mut a, TOKEN);
    assert_eq!(a.api.models.len(), 3);
    assert_eq!(a.provider.model, "not-in-list/manual");
    assert!(a.model().is_ok());
    let saved = a.api.saved.clone().unwrap();
    {
        let f = a.api.backend.0.lock().unwrap();
        assert_eq!(f.requests, [p(URL)]);
        assert_eq!(f.entries.len(), 1);
        assert!(f.entries.contains_key(&saved.account()));
        let json = f.metadata.clone().unwrap();
        assert!(!json.to_string().contains(TOKEN));
        assert!(!json.to_string().contains(&a.goal));
        assert_eq!(
            SavedConnection::from_value(json).unwrap().account(),
            saved.account()
        );
    }
    a.consent = true;
    a.provider.model = "manual/fallback".into();
    a.save_model_choice();
    assert!(!a.consent);
    assert_eq!(a.api.saved.as_ref().unwrap().account(), saved.account());
    assert_eq!(
        a.api.saved.as_ref().unwrap().provider.model,
        "manual/fallback"
    );
    a.api_mode(&ctx, false);
    assert!(a.secret.is_empty() && a.api.models.is_empty());
    assert_eq!(a.api.backend.0.lock().unwrap().entries.len(), 1);
    a.api_mode(&ctx, true);
    settle(&ctx, &mut a);
    assert_eq!(a.provider.model, "manual/fallback");
    assert_eq!(a.api.backend.0.lock().unwrap().requests.len(), 2);
    assert!(a.model().is_ok());
    assert!(!a.consent);
}

#[test]
fn unavailable_locked_or_no_default_never_create_a_phantom_saved_key() {
    for fault in [Error::Unavailable, Error::NoDefault, Error::Locked] {
        let (ctx, mut a) = new_client();
        a.api.backend.0.lock().unwrap().vault_error = Some(fault);
        save(&ctx, &mut a, TOKEN);
        assert!(a.api.bad && a.api.notice.contains(&fault.to_string()));
        assert!(a.api.saved.is_none());
        assert!(a.api.input.as_str() == TOKEN && a.api.retry);
        assert!(a.secret.is_empty() && a.model().is_err());
        let io = a.api.backend.0.clone();
        let mut f = io.lock().unwrap();
        assert!(f.entries.is_empty() && f.requests.is_empty());
        assert_eq!(f.metadata, Some(json!({"version":1,"empty":true})));
        f.vault_error = None;
        drop(f);
        a.save_api_key(&ctx);
        settle(&ctx, &mut a);
        assert!(a.api.input.is_empty() && !a.api.bad && !a.api.retry);
        assert_eq!(a.api.models.len(), 3);
        assert_eq!(io.lock().unwrap().entries.len(), 1);
    }
    assert_ne!(Error::NoDefault.to_string(), Error::Locked.to_string());
    assert_ne!(Error::NoDefault.to_string(), Error::Unavailable.to_string());
}

#[test]
fn failure_to_reserve_metadata_never_touches_vault_and_retry_draft_is_scoped() {
    for action in 0..4 {
        let (ctx, mut a) = new_client();
        a.api.backend.0.lock().unwrap().write_error = true;
        save(&ctx, &mut a, TOKEN);
        assert!(a.api.bad && a.api.notice.contains(IO));
        assert!(a.api.saved.is_none());
        assert!(a.api.input.as_str() == TOKEN);
        assert!(a.api.backend.0.lock().unwrap().entries.is_empty());
        match action {
            0 => a.api_mode(&ctx, false),
            1 => a.disarm_background(),
            2 => {
                a.provider.endpoint.push_str("/other");
                a.api_destination_changed();
            }
            _ => {
                a.page = Page::General;
                a.poll_api(&ctx);
            }
        }
        assert!(a.api.input.is_empty() && !a.api.retry);
        assert!(a.secret.is_empty() && !a.consent);
    }
}

#[test]
fn failed_address_can_be_corrected_but_legacy_records_require_proven_absence() {
    let (ctx, mut a) = new_client();
    a.provider.endpoint = "https://api.example.com".into();
    let io = a.api.backend.0.clone();
    io.lock().unwrap().vault_error = Some(Error::NoDefault);
    save(&ctx, &mut a, TOKEN);
    assert!(a.api.saved.is_none());
    a.provider.endpoint = URL.into();
    a.api_destination_changed();
    assert!(a.api.input.is_empty());
    io.lock().unwrap().vault_error = None;
    save(&ctx, &mut a, OTHER);
    assert_eq!(io.lock().unwrap().requests, [p(URL)]);
    let previous = a.api.saved.clone().unwrap();
    a.api.vault = VaultState::Unverified;
    a.api_destination_changed();
    a.provider.endpoint = "https://api.example.com/api/v1".into();
    save(&ctx, &mut a, TOKEN);
    assert!(a.api.bad && a.secret.is_empty());
    assert_eq!(a.api.saved.as_ref().unwrap().account(), previous.account());
    assert_eq!(io.lock().unwrap().entries.len(), 1);
    // Simulate a descriptor from an older app whose vault write never succeeded.
    io.lock().unwrap().entries.clear();
    a.save_api_key(&ctx);
    settle(&ctx, &mut a);
    assert!(!a.api.bad && !a.secret.is_empty());
    assert_ne!(a.api.saved.as_ref().unwrap().account(), previous.account());
    assert_eq!(io.lock().unwrap().entries.len(), 1);
    assert_eq!(io.lock().unwrap().requests.len(), 2);
}

#[test]
fn uncertain_write_preserves_recovery_descriptor_not_authorization() {
    for fault in [Error::TimedOut, Error::OperationFailed] {
        let (ctx, mut a) = new_client();
        a.api.backend.0.lock().unwrap().vault_error = Some(fault);
        save(&ctx, &mut a, TOKEN);
        assert!(a.api.saved.is_some() && a.api.vault == VaultState::Unverified);
        assert!(a.api.bad && a.api.notice.contains("не подтверждена"));
        assert!(a.secret.is_empty() && !a.consent);
        assert!(a.api.backend.0.lock().unwrap().requests.is_empty());
        a.api.backend.0.lock().unwrap().vault_error = None;
        a.restore_api(&ctx);
        settle(&ctx, &mut a);
        assert!(a.api.vault == VaultState::Missing);
        assert!(a.secret.is_empty() && a.api.input.is_empty());
    }
}

#[test]
fn stale_vault_result_cannot_activate_a_changed_hidden_or_local_destination() {
    for action in 0..5 {
        let (ctx, mut a) = new_client();
        a.api.input.push_str(TOKEN);
        a.save_api_key(&ctx);
        assert!(a.api.busy());
        match action {
            0 => a.api_mode(&ctx, false),
            1 => a.tray_hidden = true,
            2 => a.provider.endpoint = "https://api.example.com/api/v1".into(),
            3 => a.exit_requested = true,
            _ => a.disarm_background(),
        }
        settle(&ctx, &mut a);
        assert!(a.secret.is_empty() && !a.consent && a.api.input.is_empty());
        assert!(a.api.models.is_empty() && a.api.backend.0.lock().unwrap().requests.is_empty());
        assert!(a.api.saved.is_some());
    }
}

#[test]
fn catalog_response_is_nonselecting_and_cancelled_results_are_dropped() {
    let (ctx, mut a) = new_client();
    a.provider.model = "manual/vision".into();
    save(&ctx, &mut a, TOKEN);
    assert_eq!(a.provider.model, "manual/vision");
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    a.api.catalog = Some(Catalog {
        account: a.api.active_account.clone().unwrap(),
        stop: stop.clone(),
        response: rx,
    });
    tx.send(Ok(vec!["stale/vision".into()])).unwrap();
    a.api_destination_changed();
    assert!(stop.load(Ordering::Acquire));
    a.poll_api(&ctx);
    assert!(a.api.models.is_empty());
    assert_eq!(a.provider.model, "manual/vision");
}

#[test]
fn exact_path_kind_and_namespace_are_rechecked_before_network_or_task() {
    for action in 0..4 {
        let (ctx, mut a) = new_client();
        a.provider.model = "manual/vision".into();
        save(&ctx, &mut a, TOKEN);
        assert!(a.model().is_ok());
        match action {
            0 => a.provider.endpoint = "https://api.example.com/api/v1".into(),
            1 => a.provider.endpoint = "https://new.example.com/v1".into(),
            2 => a.api.saved.as_mut().unwrap().namespace = "a".repeat(64),
            _ => a.provider.model = TOKEN.into(),
        }
        assert!(a.model().is_err());
        a.fetch_models(&ctx);
        assert!(a.api.catalog_error && !a.api.fetching());
        assert_eq!(a.api.backend.0.lock().unwrap().requests.len(), 1);
    }
}

#[test]
fn invalid_model_and_refresh_error_preserve_last_known_choice_and_key() {
    let (ctx, mut a) = new_client();
    a.provider.model = "manual/ok".into();
    save(&ctx, &mut a, TOKEN);
    a.provider.model = "invalid model".into();
    a.save_model_choice();
    assert!(a.api.bad);
    assert_eq!(a.api.saved.as_ref().unwrap().provider.model, "manual/ok");
    let old = a.api.models.clone();
    a.api.backend.0.lock().unwrap().list_error = Some("HTTP 401".into());
    a.fetch_models(&ctx);
    settle(&ctx, &mut a);
    assert!(a.api.catalog_error && a.api.models_notice.contains("401"));
    assert_eq!(a.api.models, old);
    assert_eq!(a.provider.model, "invalid model");
    assert!(a.secret.as_str() == TOKEN);
}

#[test]
fn delete_is_exact_and_failed_deletion_does_not_detach_original() {
    let (ctx, mut a) = new_client();
    save(&ctx, &mut a, TOKEN);
    let io = a.api.backend.0.clone();
    let account = a.api.saved.as_ref().unwrap().account();
    io.lock().unwrap().vault_error = Some(Error::Locked);
    a.forget_api_key(&ctx);
    settle(&ctx, &mut a);
    assert_eq!(a.api.saved.as_ref().unwrap().account(), account);
    assert!(io.lock().unwrap().entries.contains_key(&account));
    assert!(a.api.bad);
    io.lock().unwrap().vault_error = None;
    a.forget_api_key(&ctx);
    settle(&ctx, &mut a);
    assert!(a.api.saved.is_none() && io.lock().unwrap().entries.is_empty());
    assert!(a.secret.is_empty() && a.api.input.is_empty() && a.api.models.is_empty());
}

mod form;

#[test]
fn locked_replacement_preserves_old_binding_and_succeeds_after_manual_retry() {
    let (ctx, mut a) = new_client();
    a.provider.model = "older/vision".into();
    save(&ctx, &mut a, TOKEN);
    let io = a.api.backend.0.clone();
    let identity = a.api.saved.as_ref().unwrap().account();
    io.lock().unwrap().vault_error = Some(Error::Locked);
    a.provider.model = "newer/vision".into();
    save(&ctx, &mut a, OTHER);
    assert!(a.api.bad && a.api.retry && a.api.input.as_str() == OTHER);
    assert!(a.secret.is_empty() && a.api.models.is_empty());
    {
        let mut f = io.lock().unwrap();
        assert!(f.entries[&identity].as_str() == TOKEN);
        assert_eq!(f.metadata.as_ref().unwrap()["model"], "older/vision");
        assert_eq!(f.requests.len(), 1);
        f.vault_error = None;
    }
    a.save_api_key(&ctx);
    settle(&ctx, &mut a);
    let f = io.lock().unwrap();
    assert_eq!(f.entries.len(), 1);
    assert!(f.entries[&identity].as_str() == OTHER);
    assert_eq!(f.metadata.as_ref().unwrap()["model"], "newer/vision");
    assert_eq!(f.requests.len(), 2);
}

#[test]
fn same_host_different_provider_kind_requires_a_new_binding() {
    let (ctx, mut a) = new_client();
    a.provider = p(Kind::OpenAi.endpoint());
    a.provider.model = "fixture/manual".into();
    save(&ctx, &mut a, TOKEN);
    assert!(a.model().is_ok());
    a.provider.kind = Kind::OpenAi;
    // Even if a future UI change forgets the usual destination reset.
    assert!(a.model().is_err());
    a.fetch_models(&ctx);
    assert!(a.api.catalog_error && !a.api.fetching());
    assert_eq!(a.api.backend.0.lock().unwrap().requests.len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn explicit_storage_probe_never_commits_a_retry_or_contacts_a_provider() {
    let (ctx, mut a) = new_client();
    let io = a.api.backend.0.clone();
    a.check_store(&ctx);
    assert!(!a.api.busy());
    io.lock().unwrap().vault_error = Some(Error::NoDefault);
    save(&ctx, &mut a, TOKEN);
    assert!(a.api.bad && a.api.can_check_store && a.api.retry);
    let descriptor = io.lock().unwrap().metadata.clone();
    io.lock().unwrap().vault_error = Some(Error::Locked);
    a.check_store(&ctx);
    assert!(a.api.busy());
    a.check_store(&ctx); // only one worker at a time
    settle(&ctx, &mut a);
    assert!(a.api.can_check_store && a.api.bad);
    assert_eq!(a.api.notice, Error::Locked.to_string());
    io.lock().unwrap().vault_error = None;
    a.check_store(&ctx);
    settle(&ctx, &mut a);
    assert!(!a.api.bad && !a.api.can_check_store);
    assert!(a.api.input.as_str() == TOKEN && a.api.retry);
    assert!(a.api.saved.is_none() && a.secret.is_empty() && a.model().is_err());
    let f = io.lock().unwrap();
    assert_eq!(f.status_checks, 2);
    assert!(f.entries.is_empty() && f.requests.is_empty());
    assert_eq!(f.metadata, descriptor);
    drop(f);
    a.save_api_key(&ctx);
    settle(&ctx, &mut a);
    assert!(a.secret.as_str() == TOKEN && a.api.input.is_empty());
    assert_eq!(io.lock().unwrap().requests.len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn stale_storage_probe_cannot_restore_a_discarded_form() {
    for abandon in 0..4 {
        let (ctx, mut a) = new_client();
        let io = a.api.backend.0.clone();
        io.lock().unwrap().vault_error = Some(Error::NoDefault);
        save(&ctx, &mut a, TOKEN);
        io.lock().unwrap().vault_error = None;
        a.check_store(&ctx);
        match abandon {
            0 => a.api_destination_changed(),
            1 => a.api_mode(&ctx, false),
            2 => a.disarm_background(),
            _ => a.page = Page::General,
        }
        settle(&ctx, &mut a);
        assert!(a.api.notice.is_empty() && !a.api.can_check_store);
        assert!(a.api.input.is_empty() && !a.api.retry && a.secret.is_empty());
        assert_eq!(io.lock().unwrap().status_checks, 1);
        assert!(io.lock().unwrap().requests.is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn local_metadata_failure_does_not_offer_an_irrelevant_service_probe() {
    let (ctx, mut a) = new_client();
    a.api.backend.0.lock().unwrap().write_error = true;
    save(&ctx, &mut a, TOKEN);
    assert!(a.api.bad && !a.api.can_check_store);
    a.check_store(&ctx);
    assert!(!a.api.busy());
}

#[test]
fn cleared_credential_draft_does_not_keep_its_old_allocation() {
    let (_, mut a) = new_client();
    a.api.input.push_str(TOKEN);
    a.api.input.clear();
    assert!(a.api.input.capacity() >= TOKEN.len());
    a.api.discard_input();
    assert_eq!(a.api.input.capacity(), 0);
    a.api.discard_input();
    assert_eq!(a.api.input.capacity(), 0);
}
