use super::*;
use russh::keys::load_secret_key;
use std::{
    fs,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires local OpenSSH sshd and ssh-keygen"]
fn local_openssh() {
    let core = crate::session::new_core(String::new());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(check(&core));
}

async fn check(core: &crate::session::Core) {
    let tmp = tempfile::tempdir_in(fs::canonicalize("target").unwrap()).unwrap();
    let root = tmp.path();
    let home = root.join("files");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("한글 파일.txt"), "demo").unwrap();
    let host = root.join("host");
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&host)
            .status()
            .unwrap()
            .success()
    );
    let trust = Trust::new(root.join("trust"), "localhost", 22);
    trust
        .approve(
            &load_secret_key(&host, None)
                .unwrap()
                .public_key()
                .fingerprint(HashAlg::Sha256)
                .to_string(),
        )
        .unwrap();
    let client_key = root.join("한글 key");
    let phrase = "synthetic test only";
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-a", "1", "-N", phrase, "-f"])
            .arg(&client_key)
            .status()
            .unwrap()
            .success()
    );
    let private = || Zeroizing::new(client_key.to_str().unwrap().to_string());
    let error = read_key(private(), true, Zeroizing::new("wrong".into()))
        .err()
        .unwrap();
    assert_eq!(error, "Check the private key format and passphrase.");
    let auth = root.join("authorized_keys");
    fs::copy(client_key.with_extension("pub"), &auth).unwrap();
    let user = Command::new("id").arg("-un").output().unwrap();
    let user = std::str::from_utf8(&user.stdout).unwrap().trim();
    assert!(!user.is_empty() && user != "root");
    let (local, remote) = UnixStream::pair().unwrap();
    let sshd = ["/usr/bin/sshd", "/usr/sbin/sshd"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .expect("OpenSSH sshd");
    let mut child = Command::new(sshd)
        .args(["-i", "-e", "-f", "/dev/null", "-h"])
        .arg(host)
        .args([
            "-o",
            "LogLevel=ERROR",
            "-o",
            "AuthenticationMethods=publickey",
            "-o",
            "DisableForwarding=yes",
            "-o",
            "PermitUserRC=no",
        ])
        .arg("-o")
        .arg(format!("AuthorizedKeysFile={}", auth.display()))
        .arg("-o")
        .arg(format!(
            "Subsystem=sftp internal-sftp -d {}",
            home.display()
        ))
        .stdin(Stdio::from(OwnedFd::from(remote.try_clone().unwrap())))
        .stdout(Stdio::from(OwnedFd::from(remote)))
        .spawn()
        .unwrap();
    local.set_nonblocking(true).unwrap();
    let stream = tokio::net::UnixStream::from_std(local).unwrap();
    let result = timeout(Duration::from_secs(6), async {
        let handler = Verifier {
            trust,
            link: core.link.clone(),
        };
        let mut session = client::connect_stream(Default::default(), stream, handler).await?;
        authenticate(
            &mut session,
            user,
            LoginMethod::PrivateKey {
                key: private(),
                from_file: true,
                passphrase: Zeroizing::new(phrase.into()),
            },
        )
        .await
        .unwrap();
        core.link.publish(Phase::Online, String::new(), None);
        let wait_panel = || async {
            while core.panel(0).busy {
                core.link.changed.notified().await;
            }
            core.panel(0)
        };
        let transfer = async {
            use crate::ffi::FileOp;
            let panel = wait_panel().await;
            assert_eq!(panel.path, home.to_str().unwrap(), "{}", panel.message);
            let name = "한글 파일.txt";
            assert!(panel.entries.iter().any(|e| e.name == name && e.size == 4));
            let copy = root.join("복사본.txt");
            for (op, remote, local) in [
                (FileOp::Download, name, root),
                (FileOp::Upload, "복사본.txt", copy.as_path()),
            ] {
                assert!(core.file_action(
                    core.state().id,
                    panel.revision,
                    op,
                    remote.into(),
                    local.to_str().unwrap().into()
                ));
                let finished = wait_panel().await;
                assert!(finished.complete, "{}", finished.message);
                if op == FileOp::Download {
                    fs::rename(root.join(name), &copy).unwrap();
                }
            }
            assert_eq!(fs::read(home.join("복사본.txt")).unwrap(), b"demo");
        };
        tokio::select! {
            _ = crate::files::run(&session, &core.link) => panic!("file task ended"),
            _ = transfer => {}
        }
        Ok::<_, russh::Error>(())
    })
    .await;
    let _ = child.kill();
    child.wait().unwrap();
    result.unwrap().unwrap();
}
