//! Opening the journal, its key, what gets recorded and what happens when it cannot be.

use super::*;
use apex_journal::ActorKind;
use std::time::Instant;

#[test]
fn the_device_key_is_made_once_kept_private_and_used_again() {
    let dir = Temp::new("key");
    let first = start(&dir);
    let status = first.status();
    assert_eq!(status.state, JournalState::Open, "{status:?}");
    assert!(status.open && status.verified);
    let (id, public) = (status.journal_id.unwrap(), status.public_key.unwrap());
    let key = std::fs::read(dir.key()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.key()), 0o600);
        assert_eq!(mode(&dir.0.join(KEY_DIR)), 0o700);
    }
    stop(&first);

    let second = start(&dir);
    let status = second.status();
    assert_eq!(status.state, JournalState::Open, "{status:?}");
    assert_eq!(status.journal_id.as_deref(), Some(id.as_str()));
    assert_eq!(status.public_key.as_deref(), Some(public.as_str()));
    assert_eq!(std::fs::read(dir.key()).unwrap(), key);
    stop(&second);
    assert_eq!(of_kind(&records(&dir), "shadow.session").len(), 2);
}

#[test]
fn a_journal_whose_key_has_gone_is_not_given_a_new_one() {
    let dir = Temp::new("lost-key");
    stop(&start(&dir));
    std::fs::remove_file(dir.key()).unwrap();
    let before = journal_lines(&dir);

    let shadow = start(&dir);

    let status = shadow.status();
    assert_eq!(status.state, JournalState::Failed, "{status:?}");
    assert!(!status.open && !status.verified);
    assert!(
        status.error.as_deref().unwrap().contains("key is missing"),
        "{status:?}"
    );
    assert!(!dir.key().exists(), "no new key");
    assert_eq!(journal_lines(&dir), before);
    let said = activity(&dir.0, "journal.unavailable");
    assert_eq!(said.len(), 1);
    assert!(!said[0].ok);
    stop(&shadow);
}

#[test]
fn a_journal_that_does_not_verify_is_reported_and_left_alone() {
    let dir = Temp::new("tampered");
    let shadow = start(&dir);
    shadow.observe(&event("paper", "", "submitted", intent("r1")), true);
    shadow.flush();
    stop(&shadow);
    let tampered = journal_lines(&dir).replacen("AAPL", "MSFT", 1);
    std::fs::write(dir.journal().join(JOURNAL_FILE), &tampered).unwrap();

    let shadow = start(&dir);
    shadow.observe(&event("paper", "", "submitted", intent("r2")), true);
    shadow.flush();

    let status = shadow.status();
    assert_eq!(status.state, JournalState::Failed, "{status:?}");
    assert!(status.error.as_deref().unwrap().contains("did not verify"));
    assert_eq!(status.dropped_events, 1);
    assert_eq!(status.last_seq, None);
    assert!(!status.shadow.running);
    assert_eq!(journal_lines(&dir), tampered);
    assert_eq!(activity(&dir.0, "journal.unavailable").len(), 1);
    stop(&shadow);
}

#[test]
fn an_event_is_recorded_with_who_did_it_and_which_version_of_what() {
    let dir = Temp::new("actor");
    let shadow = start(&dir);
    let mut placed = event("paper", "", "submitted", intent("r1"));
    placed.actor = "automation".into();
    placed.source = Some(OrderAuditSource {
        kind: "automation".into(),
        id: "rule-7".into(),
        version: Some(3),
        hash: Some("abc".into()),
        model_id: Some("m-1".into()),
        model_version: Some(2),
    });
    shadow.observe(&placed, true);
    let mut kill = event("", "", "kill_switch", json!({"phase": "start"}));
    kill.source = Some(OrderAuditSource::new("kill_switch", ""));
    shadow.observe(&kill, true);
    shadow.flush();
    stop(&shadow);

    let records = records(&dir);
    let session = of_kind(&records, "shadow.session")[0].payload["session"]
        .as_str()
        .unwrap()
        .to_string();
    let submitted = &of_kind(&records, "app.submitted")[0];
    assert_eq!(submitted.actor.kind, ActorKind::Automation);
    assert_eq!(submitted.actor.id, "rule-7");
    assert_eq!(submitted.actor.session.as_deref(), Some(session.as_str()));
    let code = submitted.actor.code.as_ref().unwrap();
    assert_eq!((code.version, code.hash.as_str()), (3, "abc"));
    let model = submitted.actor.model.as_ref().unwrap();
    assert_eq!((model.id.as_str(), model.version), ("m-1", Some(2)));
    let payload = &submitted.payload;
    assert_eq!(payload["broker_id"], "paper");
    assert_eq!(payload["event"], "submitted");
    assert_eq!(payload["actor"], "automation");
    assert_eq!(payload["source"]["id"], "rule-7");
    assert_eq!(payload["data"]["request"]["quantity"], 2.0);
    assert_eq!(payload["ledger_recorded"], true);
    assert!(payload["observed_at_us"].as_i64().unwrap() > 0);
    let kill = &of_kind(&records, "app.kill_switch")[0];
    assert_eq!(kill.actor.kind, ActorKind::User);
    assert_eq!(kill.actor.id, "kill_switch");
}

#[test]
fn credentials_in_error_texts_do_not_reach_the_journal() {
    let dir = Temp::new("redact");
    let shadow = start(&dir);
    let url = "error sending request for url (https://u:CANARY1@api.example.com/x?api_key=CANARY2)";
    shadow.observe(
        &event(
            "zerodha",
            "",
            "outcome_unknown",
            json!({"request_id": "r1", "reason": url}),
        ),
        true,
    );
    shadow.observe(
        &event(
            "",
            "",
            "kill_switch",
            json!({"phase": "done", "failed": [url]}),
        ),
        true,
    );
    shadow.flush();
    stop(&shadow);

    let text = journal_lines(&dir);
    assert!(!text.contains("CANARY"), "{text}");
    assert!(
        text.contains("api.example.com"),
        "the rest of the text stays"
    );
}

/// An old ledger that cannot write.
struct FullDisk;

impl OrderAuditSink for FullDisk {
    fn record(&self, _: OrderAuditEvent) -> Result<(), String> {
        Err("the disk is full".into())
    }
}

#[test]
fn the_sink_answers_as_the_ledger_does_and_the_journal_notes_a_refusal() {
    let dir = Temp::new("passthrough");
    let shadow = start(&dir);
    let sink = ShadowSink::new(FullDisk, shadow.clone());

    let answer = sink.record(event("zerodha", "", "submitted", intent("r1")));

    assert_eq!(answer, Err("the disk is full".into()));
    shadow.flush();
    stop(&shadow);
    let submitted = &of_kind(&records(&dir), "app.submitted")[0];
    assert_eq!(submitted.payload["ledger_recorded"], false);
}

#[test]
fn a_stalled_shadow_never_holds_up_the_caller_and_records_what_it_lost() {
    let dir = Temp::new("stall");
    let hold = Arc::new(Mutex::new(()));
    let mut options = options(&dir);
    options.queue_capacity = 4;
    options.hold = Some(hold.clone());
    let stalled = hold.lock().unwrap();
    let shadow = Shadow::start(options);

    let began = Instant::now();
    for n in 0..100 {
        shadow.observe(
            &event("paper", &format!("o{n}"), "cancel_requested", json!({})),
            true,
        );
    }
    assert!(
        began.elapsed() < Duration::from_secs(1),
        "offering events waited: {:?}",
        began.elapsed()
    );
    let dropped = shadow.status().dropped_events;
    assert!(dropped >= 90, "{dropped}");

    drop(stalled);
    shadow.flush();
    // Room again: this one goes in.
    shadow.observe(
        &event("paper", "after", "cancel_requested", json!({})),
        true,
    );
    shadow.flush();
    stop(&shadow);

    let records = records(&dir);
    let kept = of_kind(&records, "app.cancel_requested");
    let lost: u64 = of_kind(&records, "shadow.gap")
        .iter()
        .map(|r| r.payload["dropped"].as_u64().unwrap())
        .sum();
    assert_eq!(kept.len() as u64 + lost, 101);
    assert_eq!(lost, dropped);
    assert_eq!(kept.last().unwrap().payload["order_id"], "after");
    // The gap is where the loss happened: before the event that came after it.
    let position = |kind: &str| records.iter().position(|r| r.kind == kind).unwrap();
    let last = records
        .iter()
        .position(|r| r.payload["order_id"] == "after")
        .unwrap();
    assert!(position("shadow.gap") < last);
    assert!(!activity(&dir.0, "journal.gap").is_empty());
}

#[test]
fn a_panic_in_the_shadow_is_reported_and_the_caller_carries_on() {
    let dir = Temp::new("panic");
    let shadow = start(&dir);

    let broken = shadow.clone();
    let asked = std::thread::spawn(move || broken.with_book(|_| panic!("a bug in the shadow")));
    let _: std::thread::Result<Option<()>> = asked.join();

    // The activity entry is the last thing the report does.
    let began = Instant::now();
    while activity(&dir.0, "journal.failed").is_empty() {
        assert!(began.elapsed() < Duration::from_secs(20), "not reported");
        std::thread::sleep(Duration::from_millis(10));
    }
    shadow.observe(&event("paper", "", "submitted", intent("r1")), true);
    let status = shadow.status();
    assert_eq!(status.state, JournalState::Failed);
    assert!(status.error.as_deref().unwrap().contains("panicked"));
    assert!(status.dropped_events >= 1, "{status:?}");
    stop(&shadow);
}

#[test]
fn the_risk_state_a_run_starts_with_and_every_reset_are_recorded() {
    let dir = Temp::new("risk");
    let shadow = start(&dir);
    shadow.risk_state(true, Some("Max daily loss reached".into()), -120.5, 100.0);
    shadow.observe(
        &event(
            "",
            "",
            "risk_halt",
            json!({"reason": "Max daily loss reached"}),
        ),
        true,
    );
    shadow.risk_reset(
        "user",
        true,
        Some("Max daily loss reached".into()),
        -120.5,
        100.0,
    );
    shadow.flush();
    stop(&shadow);

    let records = records(&dir);
    let state = &of_kind(&records, "app.risk_state")[0].payload["data"];
    assert_eq!(state["halted"], true);
    assert_eq!(state["session_pnl"], -120.5);
    assert_eq!(of_kind(&records, "app.risk_halt").len(), 1);
    let reset = &of_kind(&records, "app.risk_reset")[0];
    assert_eq!(reset.actor.kind, ActorKind::User);
    assert_eq!(reset.payload["data"]["was_halted"], true);
    assert_eq!(reset.payload["data"]["reason"], "Max daily loss reached");
    assert_eq!(reset.payload["data"]["max_daily_loss"], 100.0);
}

#[test]
fn the_status_reports_the_head_and_the_newest_checkpoint_in_the_documented_shape() {
    let dir = Temp::new("status");
    let shadow = start(&dir);
    shadow.observe(&event("paper", "", "submitted", intent("r1")), true);
    shadow.flush();
    let head = shadow.status().last_seq.unwrap();
    // An idle journal signs what it holds within a second.
    let began = Instant::now();
    let status = loop {
        let status = shadow.status();
        if status
            .last_checkpoint
            .as_ref()
            .is_some_and(|c| c.seq == status.last_seq.unwrap())
        {
            break status;
        }
        assert!(began.elapsed() < Duration::from_secs(20), "{status:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.last_seq.unwrap() >= head);

    let json = serde_json::to_value(&status).unwrap();
    let keys = |value: &Value| {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    };
    assert_eq!(
        keys(&json),
        [
            "breaks",
            "directory",
            "dropped_events",
            "error",
            "failed_events",
            "journal_id",
            "last_checkpoint",
            "last_seq",
            "open",
            "public_key",
            "recovered",
            "shadow",
            "state",
            "verified"
        ]
    );
    assert_eq!(json["state"], "open");
    assert_eq!(keys(&json["last_checkpoint"]), ["head", "seq", "ts_us"]);
    assert_eq!(
        keys(&json["shadow"]),
        ["anomalies", "error", "last_compared_at", "running"]
    );
    stop(&shadow);
    assert_eq!(shadow.status().state, JournalState::Closed);
}
