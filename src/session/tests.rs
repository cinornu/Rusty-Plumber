use super::*;
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, PrivateKey},
    server::{self, Session},
};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

#[test]
fn cancel_is_scoped_and_final() {
    let mut core = new_core(String::new());
    let id = core.state().id;
    let (tx, mut rx) = oneshot::channel();
    core.link
        .publish(Phase::Login, String::new(), Some(Reply::Login(tx)));
    let other = Token {
        session: 42,
        attempt: 1,
    };
    core.stop(other);
    assert_eq!(core.state().phase, Phase::Login);
    assert!(!core.login(other, "guest".into(), "fake".into()));
    assert!(!core.login_key(other, "guest".into(), "fake".into(), false, "".into()));
    core.stop(id);
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    assert!(!core.login(id, "guest".into(), "fake".into()));
    assert!(!core.link.publish(Phase::Online, String::new(), None));
    assert!(!core.input(id, b"stale".to_vec()));
}

struct Echo(Arc<AtomicUsize>, russh::keys::PublicKey);
impl server::Handler for Echo {
    type Error = russh::Error;
    async fn auth_password(&mut self, user: &str, pass: &str) -> Result<server::Auth, Self::Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(if user == "demo" && pass == "synthetic" {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }
    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        Ok(if user == "demo" && key.public_key == &self.1 {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }
    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }
    async fn pty_request(
        &mut self,
        ch: ChannelId,
        term: &str,
        w: u32,
        h: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!((term, w, h), ("xterm-256color", 80, 24));
        s.channel_success(ch)
    }
    async fn shell_request(&mut self, ch: ChannelId, s: &mut Session) -> Result<(), Self::Error> {
        s.channel_success(ch)
    }
    async fn exec_request(
        &mut self,
        ch: ChannelId,
        _: &[u8],
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        s.channel_success(ch)?;
        s.data(ch,b"cpu 1 0 0 1 0 0 0 0\ncpu 2 0 0 4 0 0 0 0\nMemTotal: 2048 kB\nMemAvailable: 1024 kB\nusers 2\n".to_vec())?;
        s.eof(ch)?;
        s.close(ch)
    }
    async fn subsystem_request(
        &mut self,
        ch: ChannelId,
        _: &str,
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        s.channel_failure(ch)
    }
    async fn data(
        &mut self,
        ch: ChannelId,
        data: &[u8],
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        s.data(ch, data.to_vec())?;
        s.eof(ch)?;
        s.close(ch)
    }
}

fn reach(core: &Core, want: Phase) {
    core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let s = core.state();
                if s.phase == want {
                    return;
                }
                assert_ne!(s.phase, Phase::Closed, "{}", s.detail);
                core.link.changed.notified().await;
            }
        })
        .await
        .expect("Expected SSH phase");
    })
}

fn save_and_wait(core: &Core, path: &std::path::Path) -> String {
    assert!(core.save(path.to_string_lossy().into_owned()));
    core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let result = core.save_result();
                if !result.is_empty() {
                    return result;
                }
                core.link.changed.notified().await;
            }
        })
        .await
        .expect("Expected log save result")
    })
}

#[test]
#[ignore = "binds a temporary IPv4 loopback port"]
fn local_ssh() {
    let root = tempfile::tempdir().unwrap();
    let mut core = new_core(root.path().to_string_lossy().into_owned());
    let sock = core
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = sock.local_addr().unwrap().port();
    let calls = Arc::new(AtomicUsize::new(0));
    let server_calls = calls.clone();
    let login_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let public = login_key.public_key().clone();
    let body = login_key
        .to_openssh(russh::keys::ssh_key::LineEnding::CRLF)
        .unwrap();
    core.runtime.spawn(async move {
        let config = || {
            Arc::new(server::Config {
                keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
                auth_rejection_time: Duration::ZERO,
                ..Default::default()
            })
        };
        let first = config();
        let replacement = config();
        for i in 0..9 {
            let (stream, _) = sock.accept().await.unwrap();
            let server = Echo(server_calls.clone(), public.clone());
            let cfg = if i >= 6 {
                replacement.clone()
            } else {
                first.clone()
            };
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(cfg, stream, server).await {
                    let _ = session.await;
                }
            });
        }
    });
    let begin = |core: &mut Core, again| {
        assert!(core.start("127.0.0.1".into(), port, again, "test".into()));
        core.state().id
    };
    let mut vault = crate::vault::new_vault(root.path().to_string_lossy().into_owned());
    let mut job = vault
        .prepare_master(String::new(), "synthetic master".into())
        .unwrap();
    assert!(job.derive_master() && vault.apply_master(job));
    assert!(core.restore_tab("127.0.0.1".into(), port));
    let restored = core.state();
    assert_eq!(restored.phase, Phase::Closed);
    assert!(core.task.is_none() && core.account().is_empty() && !restored.reached_shell);
    assert!(!core.input(restored.id, b"stale".to_vec()));
    assert!(!core.start("other.example".into(), port, true, "test".into()));
    let reject = begin(&mut core, true);
    assert_eq!(reject.session, restored.id.session);
    assert_eq!(reject.attempt, 1);
    reach(&core, Phase::HostKey);
    assert_eq!(core.peer_ip(), "127.0.0.1");
    assert!(core.account().is_empty());
    core.stop(reject);
    let cancelled = begin(&mut core, true);
    reach(&core, Phase::HostKey);
    assert!(core.approve(cancelled));
    reach(&core, Phase::Login);
    core.stop(cancelled);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for attempt in 0..3 {
        let id = begin(&mut core, true);
        reach(&core, Phase::Login);
        assert!(core.account().is_empty());
        if attempt == 2 {
            assert!(!core.login_key(
                cancelled,
                "demo".into(),
                body.to_string(),
                false,
                String::new()
            ));
            assert!(core.login_key(id, "demo".into(), body.to_string(), false, String::new()));
        } else if attempt == 0 {
            assert!(vault.remember_login(&core, id, "demo".into(), "synthetic".into(), true));
            assert!(vault.profiles().is_empty());
        } else {
            assert!(!vault.use_account(&core, cancelled, 0));
            assert!(vault.use_account(&core, id, 0));
        }
        reach(&core, Phase::Online);
        assert!(vault.finish_login(&core));
        assert_eq!(vault.profiles().len(), 1);
        assert_eq!(core.account(), "demo");
        core.set_active(true);
        core.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                while core.system().cpu != "25%" || core.panel(0).busy {
                    core.link.changed.notified().await;
                }
            })
            .await
            .unwrap();
        });
        assert!(core.system().users == "2");
        assert!(core.panel(0).message.contains("refused"));
        assert!(!core.file_action(id, 0, ffi::FileOp::Home, String::new(), String::new()));
        assert!(core.file_action(id, 0, ffi::FileOp::Refresh, String::new(), String::new()));
        core.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                while core.panel(0).busy {
                    core.link.changed.notified().await;
                }
            })
            .await
            .unwrap();
        });
        assert!(core.panel(0).message.contains("refused"));
        assert_eq!(core.frame().bytes, 0);
        assert!(!core.input(cancelled, b"wrong".to_vec()));
        assert!(core.input(id, "한글 확인".as_bytes().to_owned()));
        reach(&core, Phase::Closed);
        assert_eq!(core.peer_ip(), "127.0.0.1");
        assert_eq!(core.account(), "demo");
        assert!(!core.input(id, b"stale".to_vec()));
    }
    {
        let path = root.path().to_string_lossy().into_owned();
        let mut store = crate::open_recovery(path.clone()).unwrap();
        let output_id = "c".repeat(32);
        let layout = serde_json::json!([{"rect":[0,0,900,600],"maximized":false,"floating":false,"origin":-1,
            "active":0,"book":0,"outer":[300,600],"left":[200,400],
            "tabs":[{"host":"127.0.0.1","port":port,"color":"","phase":5,"group":-1,"order":-1,"vertical":false,"weight":0,"output":output_id}]}]);
        assert!(vault.enable_output_key());
        store.save_workspace(layout.to_string(), true).unwrap();
        let mut batch = vault.output_job();
        batch.collect_output(output_id.clone(), &core);
        store.save_outputs(batch).unwrap();
        drop(store);
        let mut tab = new_core(path);
        assert!(tab.restore_tab("127.0.0.1".into(), port));
        let id = tab.state().id;
        let text = vault
            .output_job()
            .read_output(output_id, "127.0.0.1".into(), port)
            .unwrap();
        assert_eq!(text, "한글 확인\n");
        tab.set_restored_output(id, text);
        assert!(!tab.input(id, b"stale".to_vec()));
        assert_eq!(tab.search_source().text(), "한글 확인\n");
        let log = root.path().join("manual.log");
        assert_eq!(save_and_wait(&tab, &log), "Saved UTF-8");
        tab.set_restored_output(id, String::new());
        assert!(tab.search_source().text().trim().is_empty());
        assert_eq!(std::fs::read_to_string(log).unwrap(), "한글 확인\n");
    }
    let id = begin(&mut core, true);
    reach(&core, Phase::Login);
    // Attempts 1 and 2 fail and return to Phase::Login with rejection reason; attempt 3 closes.
    for _ in 0..2 {
        assert!(core.login_key(id, "other".into(), body.to_string(), false, String::new()));
        reach(&core, Phase::Login);
        assert_eq!(core.state().detail, "Public key rejected");
    }
    assert!(core.login_key(id, "other".into(), body.to_string(), false, String::new()));
    reach(&core, Phase::Closed);
    assert_eq!(core.state().detail, "Public key rejected");
    assert!(core.state().failed);
    assert!(
        core.search_source()
            .text()
            .contains("[SSH] Public key rejected")
    );
    let mismatch_id = begin(&mut core, true);
    reach(&core, Phase::HostKey);
    assert!(core.state().detail.contains("HOST KEY CHANGED"));
    assert!(core.reject(mismatch_id));
    reach(&core, Phase::Closed);
    assert!(core.state().detail.contains("HOST KEY CHANGED"));
    assert!(!vault.use_account(&core, core.state().id, 0));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let path = root.path().to_string_lossy().into_owned();
    let host = "127.0.0.1".to_string();
    let old = crate::host_fingerprint(path.clone(), host.clone(), port).unwrap();
    let mismatch = core.state().detail;
    assert!(mismatch.contains(&old));
    let received = mismatch.split_once("Received: ").unwrap().1;
    assert_ne!(received, old);
    // Explicitly approving a mismatch replaces the stored key and proceeds to Login,
    // while keeping old-fingerprint saved accounts blocked.
    let replace_id = begin(&mut core, true);
    reach(&core, Phase::HostKey);
    assert!(core.state().detail.starts_with("HOST KEY CHANGED"));
    assert!(core.approve(replace_id));
    reach(&core, Phase::Login);
    assert_eq!(
        crate::host_fingerprint(path.clone(), host.clone(), port).unwrap(),
        received
    );
    assert!(!crate::forget_host_key(
        path.clone(),
        host.clone(),
        port,
        old
    ));
    assert!(vault.choices(&core, replace_id).is_empty());
    assert!(!vault.use_account(&core, replace_id, 0));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(core.login(replace_id, "demo".into(), "synthetic".into()));
    reach(&core, Phase::Online);
    core.stop(replace_id);
    let pending = begin(&mut core, true);
    reach(&core, Phase::Login);
    assert!(crate::forget_host_key(
        path,
        host,
        port,
        received.to_owned()
    ));
    assert!(core.login(pending, "demo".into(), "synthetic".into()));
    reach(&core, Phase::Closed);
    assert!(core.state().detail.contains("Host trust changed"));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    let file = root.path().join("test.log");
    assert_eq!(save_and_wait(&core, &file), "Saved UTF-8");
    drop(core);
    let text = std::fs::read_to_string(file).unwrap();
    assert_eq!(text.matches("한글 확인").count(), 3);
    assert_eq!(text.matches("[SSH] Public key rejected").count(), 1);
    assert!(text.contains("[SSH] HOST KEY CHANGED"));
    assert!(!text.contains("Cancelled / disconnected locally"));
    assert!(!text.contains("PRIVATE KEY"));
    assert!(!text.contains("synthetic"));
}

#[test]
#[ignore = "binds a temporary IPv4 loopback port"]
fn retry_keeps_login_prompt_and_never_sends_old_key_credentials() {
    let root = tempfile::tempdir().unwrap();
    let mut core = new_core(root.path().to_string_lossy().into_owned());
    let listener = core
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = || {
        Arc::new(server::Config {
            keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
            auth_rejection_time: Duration::ZERO,
            ..Default::default()
        })
    };
    let first = config();
    let replacement = config();
    let calls = Arc::new(AtomicUsize::new(0));
    let server_calls = calls.clone();
    let (disconnect, disconnected) = oneshot::channel();
    let (closed, server_closed) = oneshot::channel();
    core.runtime.spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let first = server::run_stream(
            first.clone(),
            stream,
            Echo(server_calls.clone(), first.keys[0].public_key().clone()),
        )
        .await
        .unwrap();
        disconnected.await.unwrap();
        first
            .handle()
            .disconnect(
                russh::Disconnect::ByApplication,
                "test".into(),
                String::new(),
            )
            .await
            .unwrap();
        let _ = first.await;
        closed.send(()).unwrap();

        let (stream, _) = listener.accept().await.unwrap();
        let second = server::run_stream(
            replacement.clone(),
            stream,
            Echo(server_calls, replacement.keys[0].public_key().clone()),
        )
        .await
        .unwrap();
        let _ = second.await;
    });
    assert!(core.start("127.0.0.1".into(), port, false, "test".into()));
    let id = core.state().id;
    reach(&core, Phase::HostKey);
    assert!(core.approve(id));
    reach(&core, Phase::Login);
    assert!(core.login(id, "demo".into(), "wrong".into()));
    reach(&core, Phase::Login);
    let original_sequence = core.auth_sequence();
    let original_fp = core.link.fingerprint();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    disconnect.send(()).unwrap();
    core.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(3), server_closed)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    });
    assert_eq!(core.state().phase, Phase::Login);
    assert_eq!(core.auth_sequence(), original_sequence);
    assert!(core.login(id, "demo".into(), "synthetic".into()));
    reach(&core, Phase::HostKey);
    assert!(core.approve(id));
    reach(&core, Phase::Login);
    assert_ne!(core.link.fingerprint(), original_fp);
    assert_eq!(core.auth_sequence(), original_sequence + 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    assert!(core.login(id, "demo".into(), "synthetic".into()));
    reach(&core, Phase::Online);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    core.stop(id);
}

#[test]
fn immediate_cancel_keeps_earlier_output() {
    let root = tempfile::tempdir().unwrap();
    let mut core = new_core(root.path().to_string_lossy().into_owned());
    struct Pending;
    impl Engine for Pending {
        async fn run(self, _: Connection) -> Outcome {
            std::future::pending().await
        }
    }
    assert!(core.launch(Pending, "demo".into(), 22, false, "t1".into()));
    core.link.feed("원본".as_bytes());
    core.stop(core.state().id);
    assert!(core.launch(Pending, "demo".into(), 22, true, "t2".into()));
    core.stop(core.state().id);
    let path = root.path().join("log.txt");
    assert_eq!(save_and_wait(&core, &path), "Saved UTF-8");
    drop(core);
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(saved.contains("원본"));
    assert!(saved.contains("t2 [demo:22]"));
}

#[test]
fn saving_never_replaces_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("existing.txt");
    std::fs::write(&file, "existing").unwrap();
    let core = new_core(dir.path().to_string_lossy().into_owned());
    core.link.feed(b"new");
    assert!(save_and_wait(&core, &file).starts_with("Save failed"));
    assert_eq!(
        save_and_wait(&core, &dir.path().join("retry.log")),
        "Saved UTF-8"
    );
    drop(core);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "existing");
}

#[test]
fn tab_identity_and_input_are_isolated() {
    struct Pending;
    impl Engine for Pending {
        async fn run(self, _: Connection) -> Outcome {
            std::future::pending().await
        }
    }
    let mut a = new_core(String::new());
    let mut b = new_core(String::new());
    assert!(Arc::ptr_eq(&a.runtime, &b.runtime));
    for tab in [&mut a, &mut b] {
        assert!(tab.launch(Pending, "demo".into(), 22, false, String::new()));
        tab.link.publish(Phase::Online, String::new(), None);
    }
    let first = a.state().id;
    let second = b.state().id;
    assert_ne!(first.session, second.session);
    assert!(!b.input(first, b"wrong".to_vec()));
    assert!(a.input(first, b"a".to_vec()));
    a.stop(first);
    assert_eq!(b.state().phase, Phase::Online);
    assert!(b.input(second, b"b".to_vec()));
}

#[test]
fn search_keeps_the_selected_sessions_visible_record() {
    let mut core = new_core(String::new());
    core.resize(8, 4);
    core.link.feed(
        b"first\r\nsecond\r\nthird\r\nfourth\r\n\x1b[31mClientError\x1b[0m\r\n\x1b[8mhidden\x1b[0m",
    );
    core.stop(core.state().id);
    let original = core.search_source();
    struct Pending;
    impl Engine for Pending {
        async fn run(self, _: Connection) -> Outcome {
            std::future::pending().await
        }
    }
    assert!(core.launch(Pending, "new".into(), 22, false, String::new()));
    core.link.feed("다른 세션".as_bytes());
    let text = original.text();
    assert!(text.contains("first\n") && text.contains("ClientError"));
    assert!(!text.contains("hidden") && !text.contains("다른 세션"));
    assert_eq!(text, original.text());
    assert_eq!(core.search_source().text(), "다른 세션\n");
}

#[test]
fn account_choices_require_verified_key_and_current_attempt() {
    let root = tempfile::tempdir().unwrap();
    let mut v = crate::vault::new_vault(root.path().to_string_lossy().into_owned());
    let mut job = v
        .prepare_master(String::new(), "synthetic master".into())
        .unwrap();
    assert!(job.derive_master() && v.apply_master(job));
    let make = |host: &str, port: u16, fp: &str| {
        let mut core = new_core(String::new());
        core.endpoint = Some((host.to_owned(), port));
        let (tx, rx) = oneshot::channel();
        core.link.verified_key(fp.into());
        core.link
            .publish(Phase::Login, String::new(), Some(Reply::Login(tx)));
        (core, rx)
    };
    for user in ["first", "second", "rejected"] {
        let (core, _rx) = make("host.example", 22, "test-key");
        assert!(v.remember_login(&core, core.state().id, user.into(), "fake".into(), true));
        core.link
            .authenticated(Zeroizing::new(user.into()), "test-key".into());
        core.link.publish(
            if user == "rejected" {
                Phase::Closed
            } else {
                Phase::Online
            },
            String::new(),
            None,
        );
        assert!(v.finish_login(&core));
    }
    assert_eq!(v.profiles().len(), 2);
    for (host, port, fp) in [
        ("host.example", 22, ""),
        ("host.example", 22, "new-key"),
        ("host.example", 23, "test-key"),
        ("another.example", 22, "test-key"),
    ] {
        let (core, _rx) = make(host, port, fp);
        assert!(v.choices(&core, core.state().id).is_empty());
        assert!(!v.use_account(&core, core.state().id, 0));
    }
    let (core, mut rx) = make("HOST.example", 22, "test-key");
    let id = core.state().id;
    let choices = v.choices(&core, id);
    assert_eq!(choices.len(), 2);
    assert!(!v.use_account(&core, id, 0));
    assert!(!v.edit_account(choices[0].id, "second".into(), "fake".into(), false));
    assert!(v.use_account(&core, id, choices[1].id));
    assert!(rx.try_recv().unwrap().0.as_str() == "second");
    // The UI can miss both Connecting and the next Login; only the successful sequence saves.
    let (rapid, mut rx) = make("rapid.example", 22, "test-key");
    let rapid_id = rapid.state().id;
    assert!(v.remember_login(&rapid, rapid_id, "same".into(), "bad".into(), true));
    let (_, _, fp) = rx.try_recv().unwrap();
    assert_eq!(fp, "test-key");
    let (tx, mut retry) = oneshot::channel();
    rapid
        .link
        .publish(Phase::Login, "failed".into(), Some(Reply::Login(tx)));
    assert!(rapid.login(rapid_id, "same".into(), "good".into()));
    let (user, _, fp) = retry.try_recv().unwrap();
    rapid.link.authenticated(user, fp);
    rapid.link.publish(Phase::Online, String::new(), None);
    assert!(v.finish_login(&rapid));
    assert_eq!(v.profiles().len(), 2);

    let (pending, _rx) = make("host.example", 22, "test-key");
    assert!(v.remember_login(
        &pending,
        pending.state().id,
        "third".into(),
        "fake".into(),
        false
    ));
    v.lock_accounts();
    pending.link.publish(Phase::Online, String::new(), None);
    assert!(v.finish_login(&pending));
    assert_eq!(pending.state().phase, Phase::Online);
    let (locked, _rx) = make("host.example", 22, "test-key");
    assert!(!v.use_account(&locked, id, choices[0].id));
    assert!(locked.login(id, "manual".into(), "sample".into()));
}

#[test]
fn early_failure_stays_in_record_once() {
    let core = new_core(String::new());
    core.link.publish(Phase::Connecting, String::new(), None);
    core.link.close("TCP connection refused".into());
    core.link
        .close("SSH connection or negotiation failed".into());
    assert!(core.state().failed);
    assert_eq!(
        core.search_source().text().trim(),
        "[SSH] TCP connection refused"
    );
    let mut cancelled = new_core(String::new());
    cancelled.stop(cancelled.state().id);
    assert!(!cancelled.state().failed);
    assert!(cancelled.search_source().text().trim().is_empty());
}

#[test]
fn ssh_key_vault_login_and_deferred_save() {
    let root = tempfile::tempdir().unwrap();
    let mut v = crate::vault::new_vault(root.path().to_string_lossy().into_owned());
    let mut job = v
        .prepare_master(String::new(), "synthetic-master".into())
        .unwrap();
    assert!(job.derive_master() && v.apply_master(job));

    let make = |host: &str, port: u16, fp: &str| {
        let mut core = new_core(String::new());
        core.endpoint = Some((host.to_owned(), port));
        let (tx, rx) = oneshot::channel();
        core.link.verified_key(fp.into());
        core.link
            .publish(Phase::Login, String::new(), Some(Reply::Login(tx)));
        (core, rx)
    };

    // Remember key login immediately while unlocked
    let (core, mut rx) = make("key.example", 22, "SHA256:keyfp");
    assert!(v.remember_key_login(
        &core,
        core.state().id,
        "root".into(),
        "SYNTHETIC-PEM-KEY".into(),
        false,
        "secret-pass".into(),
        true,
    ));
    let (user, method, fp) = rx.try_recv().unwrap();
    assert_eq!(user.as_str(), "root");
    assert!(matches!(
        method,
        LoginMethod::PrivateKey { ref key, from_file: false, ref passphrase }
            if key.as_str() == "SYNTHETIC-PEM-KEY" && passphrase.as_str() == "secret-pass"
    ));
    core.link.authenticated(user, fp);
    core.link.publish(Phase::Online, String::new(), None);
    assert!(v.finish_login(&core));
    let profiles = v.profiles();
    assert_eq!(profiles.len(), 1);
    assert!(profiles[0].is_key);

    // Automatic sign-in with saved SSH key dispatches LoginMethod::PrivateKey
    let (core2, mut rx2) = make("key.example", 22, "SHA256:keyfp");
    assert!(v.use_account(&core2, core2.state().id, 0));
    let (user2, method2, _) = rx2.try_recv().unwrap();
    assert_eq!(user2.as_str(), "root");
    assert!(matches!(
        method2,
        LoginMethod::PrivateKey { ref key, from_file: false, ref passphrase }
            if key.as_str() == "SYNTHETIC-PEM-KEY" && passphrase.as_str() == "secret-pass"
    ));

    // Deferred post-login save (for vault-locked direct SSH key connect)
    let (core3, _rx3) = make("deferred.example", 2222, "SHA256:def-fp");
    let sequence = core3.auth_sequence();
    assert!(!v.save_key_account(
        &core3,
        core3.state().id,
        sequence,
        "user".into(),
        "DEFERRED-KEY".into(),
        String::new(),
        false,
    ));
    core3
        .link
        .authenticated(Zeroizing::new("user".into()), "SHA256:def-fp".into());
    core3.link.publish(Phase::Online, String::new(), None);
    assert!(v.save_key_account(
        &core3,
        core3.state().id,
        sequence,
        "user".into(),
        "DEFERRED-KEY".into(),
        String::new(),
        true,
    ));
    assert_eq!(v.profiles().len(), 2);

    for (seq, user) in [(sequence + 1, "user"), (sequence, "other")] {
        assert!(!v.save_key_account(
            &core3,
            core3.state().id,
            seq,
            user.into(),
            "DEFERRED-KEY".into(),
            String::new(),
            false,
        ));
    }
    core3.link.verified_key("SHA256:changed".into());
    assert!(
        core3
            .verified_online_target(core3.state().id, sequence, "user")
            .is_none()
    );
    core3.link.verified_key("SHA256:def-fp".into());
    core3.link.close(String::new());
    assert!(
        core3
            .verified_online_target(core3.state().id, sequence, "user")
            .is_none()
    );

    // Direct password account addition bound to verified host key during Phase::Login
    let (core4, _rx4) = make("added.example", 22, "SHA256:add-fp");
    let added_id = v.add_password_account(&core4, core4.state().id, "ops".into(), "pw123".into());
    assert_ne!(added_id, 0);
    // Duplicate username on same host:port is rejected
    assert_eq!(
        v.add_password_account(&core4, core4.state().id, "ops".into(), "pw456".into()),
        0
    );
    let added_choices = v.choices(&core4, core4.state().id);
    assert_eq!(added_choices.len(), 1);
    assert_eq!(added_choices[0].id, added_id);
    assert_eq!(added_choices[0].user, "ops");
    assert!(!added_choices[0].is_key);
    assert!(!added_choices[0].automatic);
}

#[test]
fn sftp_disabled_blocks_panel_actions() {
    let mut core = new_core(String::new());
    assert!(core.sftp_enabled());
    core.set_sftp(false);
    assert!(!core.sftp_enabled());
    let link = Arc::new(Link::new(
        Token {
            session: 99_001,
            attempt: 1,
        },
        Size(80, 24),
        None,
        core.log_config.clone(),
        "nosftp.example".into(),
        22,
        false,
    ));
    link.publish(Phase::Online, String::new(), None);
    core.link = link;
    let panel = core.panel(0);
    assert!(panel.disabled);
    assert!(!core.file_action(
        core.state().id,
        0,
        crate::ffi::FileOp::Refresh,
        String::new(),
        String::new()
    ));
    assert!(!core.file_transfer(
        core.state().id,
        0,
        true,
        vec!["/tmp/demo".into()],
        vec![false],
        String::new()
    ));
}

#[test]
fn notices_remove_terminal_escape_sequences() {
    assert_eq!(
        clean_notice("start\x1b[31m red\x07\x1b]0;title\x07\u{9b}2J\u{85}\r\nnext"),
        "start red\nnext"
    );
}
