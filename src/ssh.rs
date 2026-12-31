use crate::{
    ffi::Phase,
    session::{Connection, Engine, Link, LoginMethod, Outcome, Reply},
    trust::{Decision, Trust},
};
use russh::{
    Channel, ChannelMsg, client,
    keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key},
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};
use zeroize::Zeroizing;

pub struct Russh;
pub(crate) struct Verifier {
    trust: Trust,
    link: Arc<Link>,
}

impl client::Handler for Verifier {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            self.link.close("Host certificates are unsupported".into());
            return Ok(false);
        };
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        match self.trust.inspect(&fp) {
            Ok(Decision::Match) => {
                self.link.verified_key(fp);
                return Ok(true);
            }
            Ok(Decision::Unknown) => {
                let (tx, rx) = oneshot::channel();
                if !self.link.publish(
                    Phase::HostKey,
                    format!("{}\n{fp}", key.algorithm()),
                    Some(Reply::Key(tx)),
                ) {
                    return Ok(false);
                }
                match rx.await {
                    Ok(true) => {}
                    Ok(false) => {
                        self.link.close("Cancelled / disconnected locally".into());
                        return Ok(false);
                    }
                    Err(_) => return Ok(false),
                }
                if self.trust.approve(&fp).is_ok() {
                    self.link.verified_key(fp);
                    return Ok(true);
                }
                self.link
                    .close("Could not save host trust. Connection stopped.".into());
            }
            Ok(Decision::Mismatch(old)) => {
                let detail = format!("HOST KEY CHANGED\nStored: {old}\nReceived: {fp}");
                let (tx, rx) = oneshot::channel();
                if !self
                    .link
                    .publish(Phase::HostKey, detail.clone(), Some(Reply::Key(tx)))
                {
                    return Ok(false);
                }
                match rx.await {
                    Ok(true) => {}
                    Ok(false) | Err(_) => {
                        self.link.close(detail);
                        return Ok(false);
                    }
                }
                if self.trust.replace(&old, &fp).is_ok() {
                    self.link.verified_key(fp);
                    return Ok(true);
                }
                self.link
                    .close("Could not save host trust. Connection stopped.".into());
            }
            Err(_) => self.link.close("Could not read trusted key".into()),
        }
        Ok(false)
    }
}

fn socket_failure(error: &std::io::Error) -> &'static str {
    use std::io::ErrorKind::*;
    match error.kind() {
        ConnectionRefused => "TCP connection refused",
        TimedOut => "TCP connection timed out",
        HostUnreachable => "Host unreachable",
        NetworkUnreachable => "Network unreachable",
        ConnectionReset | ConnectionAborted | UnexpectedEof => "Connection closed by peer",
        PermissionDenied => "Network access denied",
        _ => "TCP connection failed",
    }
}
fn handshake_failure(error: russh::Error) -> &'static str {
    use russh::Error::*;
    match error {
        Version => "Invalid SSH version or server banner",
        NoCommonAlgo { .. } | UnknownAlgo => "No compatible SSH algorithms",
        Kex | KexInit => "SSH key exchange failed",
        WrongServerSig => "Server signature verification failed",
        HUP | Disconnect => "Connection closed by peer",
        IO(e) => socket_failure(&e),
        _ => "SSH connection or negotiation failed",
    }
}

async fn accepted(channel: &mut Channel<client::Msg>, link: &Link, rejected: &str) -> Outcome {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                link.feed(&data)
            }
            Some(ChannelMsg::Close | ChannelMsg::Eof | ChannelMsg::Failure) | None => {
                return Err(rejected.into());
            }
            _ => {}
        }
    }
}

pub(crate) fn load_key_text(
    key: Zeroizing<String>,
    from_file: bool,
) -> Result<Zeroizing<String>, &'static str> {
    use std::{fs, io::Read};
    const LIMIT: usize = 1024 * 1024;
    const UNREADABLE: &str = "Could not read the private key file.";
    let text = if from_file {
        let path = std::path::Path::new(key.as_str());
        if !path.is_absolute() || !path.is_file() {
            return Err(UNREADABLE);
        }
        let file = fs::File::open(path).map_err(|_| UNREADABLE)?;
        let mut data = Zeroizing::new(String::new());
        file.take((LIMIT + 1) as u64)
            .read_to_string(&mut data)
            .map_err(|_| UNREADABLE)?;
        data
    } else {
        key
    };
    if text.len() > LIMIT {
        return Err("Private key exceeds 1 MiB.");
    }
    if text.trim().is_empty() {
        return Err("Check the private key format and passphrase.");
    }
    Ok(text)
}

fn read_key(
    key: Zeroizing<String>,
    from_file: bool,
    passphrase: Zeroizing<String>,
) -> Result<russh::keys::PrivateKey, &'static str> {
    const INVALID: &str = "Check the private key format and passphrase.";
    let text = load_key_text(key, from_file)?;
    let password = (!passphrase.is_empty()).then_some(passphrase.as_str());
    decode_secret_key(text.trim(), password).map_err(|_| INVALID)
}

const MAX_LOGIN_ATTEMPTS: u8 = 3;

async fn authenticate(
    session: &mut client::Handle<Verifier>,
    user: &str,
    method: LoginMethod,
) -> Result<(), (String, bool)> {
    let (result, rejected) = match method {
        LoginMethod::Password(password) => (
            session.authenticate_password(user, password.as_str()).await,
            "Password rejected",
        ),
        LoginMethod::PrivateKey {
            key,
            from_file,
            passphrase,
        } => {
            let private = tokio::task::spawn_blocking(move || read_key(key, from_file, passphrase))
                .await
                .map_err(|_| ("Authentication error".into(), false))?
                .map_err(|msg| (msg.into(), false))?;
            let hash = if private.algorithm().is_rsa() {
                session
                    .best_supported_rsa_hash()
                    .await
                    .map_err(|_| ("Authentication error".into(), true))?
                    .flatten()
            } else {
                None
            };
            let signing = PrivateKeyWithHashAlg::new(Arc::new(private), hash);
            (
                session.authenticate_publickey(user, signing).await,
                "Public key rejected",
            )
        }
    };
    match result {
        Ok(res) if res.success() => Ok(()),
        Ok(_) => Err((rejected.into(), false)),
        Err(russh::Error::Disconnect | russh::Error::HUP) => {
            Err(("Connection closed by peer".into(), true))
        }
        Err(russh::Error::IO(e)) => Err((socket_failure(&e).into(), true)),
        Err(_) => Err(("Authentication error".into(), true)),
    }
}

async fn connect_ssh(
    host: &str,
    port: u16,
    trust: &Trust,
    link: &Arc<Link>,
) -> Result<client::Handle<Verifier>, String> {
    let config = client::Config {
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        window_size: 4 * 1024 * 1024,
        nodelay: true,
        ..Default::default()
    };
    let handler = Verifier {
        trust: trust.clone(),
        link: link.clone(),
    };
    timeout(Duration::from_secs(90), async {
        let mut peers = tokio::net::lookup_host((host, port))
            .await
            .map_err(|_| "Host name lookup failed")?;
        let mut peer = peers.next().ok_or("Host name lookup failed")?;
        let socket = loop {
            link.set_peer(peer.ip());
            match tokio::net::TcpStream::connect(peer).await {
                Ok(socket) => break socket,
                Err(error) => peer = peers.next().ok_or_else(|| socket_failure(&error))?,
            }
        };
        link.set_peer(socket.peer_addr().map_err(|e| socket_failure(&e))?.ip());
        if config.nodelay {
            let _ = socket.set_nodelay(true);
        }
        client::connect_stream(Arc::new(config), socket, handler)
            .await
            .map_err(handshake_failure)
    })
    .await
    .map_err(|_| "Connection or host confirmation timed out".to_owned())?
    .map_err(str::to_owned)
}

impl Engine for Russh {
    async fn run(self, c: Connection) -> Outcome {
        let Connection {
            host,
            port,
            keys,
            link,
            mut input,
            mut size,
            sftp,
        } = c;
        let trust = Trust::new(keys, &host, port);
        let mut session = connect_ssh(&host, port, &trust, &link).await?;
        let mut prev_user: Option<Zeroizing<String>> = None;
        let mut prev_error = String::new();
        let mut transport_broken = false;
        let (authed_user, authed_fp) = {
            let mut attempt = 1u8;
            loop {
                let (tx, mut rx) = oneshot::channel();
                if !link.publish(Phase::Login, prev_error.clone(), Some(Reply::Login(tx))) {
                    return Ok(());
                }
                let (user, method, credential_fp) = if transport_broken {
                    rx.await.map_err(|_| "Login cancelled")?
                } else {
                    tokio::select! {
                        creds = &mut rx => creds.map_err(|_| "Login cancelled")?,
                        _ = &mut session => {
                            if attempt == 1 {
                                return Err("Disconnected before authentication".into());
                            }
                            transport_broken = true;
                            rx.await.map_err(|_| "Login cancelled")?
                        }
                    }
                };
                let user_changed = prev_user
                    .as_deref()
                    .is_some_and(|prev| prev.as_str() != user.as_str());
                if transport_broken || user_changed {
                    session = connect_ssh(&host, port, &trust, &link).await?;
                    transport_broken = false;
                }
                let verified_fp = link.fingerprint();
                if !matches!(trust.inspect(&verified_fp), Ok(Decision::Match)) {
                    return Err(
                        "Host trust changed before sign-in. Reconnect and verify the host key."
                            .into(),
                    );
                }
                if credential_fp != verified_fp {
                    drop(method);
                    drop(user);
                    prev_user = None;
                    prev_error = "Host key changed. Enter credentials again.".into();
                    continue;
                }
                match timeout(
                    Duration::from_secs(30),
                    authenticate(&mut session, &user, method),
                )
                .await
                {
                    Ok(Ok(())) => break (user, credential_fp),
                    Ok(Err((reason, broken))) => {
                        if attempt >= MAX_LOGIN_ATTEMPTS {
                            return Err(reason);
                        }
                        attempt += 1;
                        prev_user = Some(user);
                        prev_error = reason;
                        transport_broken = broken;
                    }
                    Err(_) => {
                        let reason = "Authentication timed out".to_owned();
                        if attempt >= MAX_LOGIN_ATTEMPTS {
                            return Err(reason);
                        }
                        attempt += 1;
                        prev_user = Some(user);
                        prev_error = reason;
                        transport_broken = true;
                    }
                }
            }
        };
        link.authenticated(authed_user, authed_fp);
        let channel = timeout(Duration::from_secs(30), async {
            let mut channel = session
                .channel_open_session()
                .await
                .map_err(|_| "Channel unavailable")?;
            let initial = *size.borrow_and_update();
            channel
                .request_pty(true, "xterm-256color", initial.0, initial.1, 0, 0, &[])
                .await
                .map_err(|_| "PTY unavailable")?;
            accepted(&mut channel, &link, "PTY request rejected").await?;
            channel
                .request_shell(true)
                .await
                .map_err(|_| "Shell unavailable")?;
            accepted(&mut channel, &link, "Shell request rejected").await?;
            Ok::<_, String>(channel)
        })
        .await
        .map_err(|_| "PTY negotiation timed out")??;
        link.publish(Phase::Online, String::new(), None);
        let (mut reader, writer) = channel.split();
        let write = async {
            loop {
                tokio::select! {
                    msg=input.recv()=>match msg{
                        Some(data)=>writer.data_bytes(data).await.map_err(|_|"Write failed")?,
                        None=>return Ok::<(),String>(())
                    },
                    changed=size.changed()=>{
                        changed.map_err(|_|"Session closed")?;
                        let sz=*size.borrow_and_update();
                        writer.window_change(sz.0,sz.1,0,0).await.map_err(|_|"PTY resize failed")?;
                    }
                }
            }
        };
        let read = async {
            loop {
                let sync_deadline = link.screen.lock().unwrap().sync_deadline();
                if let Some(deadline) = sync_deadline {
                    tokio::select! {
                        msg = reader.wait() => match msg {
                            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                                link.feed(&data)
                            }
                            Some(ChannelMsg::Close | ChannelMsg::Eof) => return Ok(()),
                            Some(_) => {}
                            None => return Err("Connection lost".into()),
                        },
                        _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                            link.flush_sync();
                        }
                    }
                } else {
                    match reader.wait().await {
                        Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                            link.feed(&data)
                        }
                        Some(ChannelMsg::Close | ChannelMsg::Eof) => return Ok(()),
                        Some(_) => {}
                        None => return Err("Connection lost".into()),
                    }
                }
            }
        };
        if sftp {
            let files = crate::files::run(&session, &link);
            tokio::pin!(files);
            let result = tokio::select! {
                result = write => result,
                result = read => result,
                _ = link.remote.wait_stopped() => Ok(()),
                _ = crate::monitor::run(&session, &link) => Err("Monitor stopped".into()),
                _ = &mut files => Err("File service stopped".into()),
            };
            // Give any in-flight SFTP upload a brief window to remove its remote `.rp-*.part` temp file (O2-M4).
            link.remote.shutdown();
            let _ = timeout(Duration::from_secs(2), files).await;
            result
        } else {
            let result = tokio::select! {
                result = write => result,
                result = read => result,
                _ = link.remote.wait_stopped() => Ok(()),
                _ = crate::monitor::run(&session, &link) => Err("Monitor stopped".into()),
            };
            link.remote.shutdown();
            result
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod openssh;
