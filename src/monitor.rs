use crate::{
    ffi,
    session::{Core, Link},
    ssh::Verifier,
};
use russh::{ChannelMsg, client::Handle};
use std::time::Duration;
use tokio::time::{sleep, timeout};

const SAMPLE: &str = r#"export LC_ALL=C
head -n 1 /proc/stat || exit 1
sleep 1
head -n 1 /proc/stat || exit 1
grep -E '^(MemTotal|MemAvailable):' /proc/meminfo || exit 1
if users=$(who 2>/dev/null); then
    printf '%s\n' "$users" | awk 'NF {seen[$1]=1} END {for(k in seen) n++; print "users", n+0}'
fi"#;

fn cpu(row: &str) -> Option<(u64, u64)> {
    let mut fields = row.split_ascii_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let mut total = 0u64;
    let mut idle = 0u64;
    for i in 0..8 {
        let n = fields.next()?.parse::<u64>().ok()?;
        total = total.checked_add(n)?;
        if i == 3 || i == 4 {
            idle = idle.checked_add(n)?
        }
    }
    Some((total, idle))
}
fn parse(text: &str) -> Option<ffi::SystemInfo> {
    let mut rows = text.lines().filter(|r| r.starts_with("cpu "));
    let (a, i) = cpu(rows.next()?)?;
    let (b, j) = cpu(rows.next()?)?;
    let delta = b.checked_sub(a)?;
    let busy = delta.checked_sub(j.checked_sub(i)?)?;
    let pct = busy
        .checked_mul(100)?
        .checked_add(delta / 2)?
        .checked_div(delta)?;
    let value = |name: &str| {
        text.lines()
            .find_map(|r| r.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = value("MemTotal:")?;
    let used = total.checked_sub(value("MemAvailable:")?)?;
    let mem = used.checked_mul(100)?.checked_div(total)?;
    Some(ffi::SystemInfo {
        cpu: format!("{pct}%"),
        memory: format!(
            "{:.1} / {:.1} GiB ({mem}%)",
            used as f64 / 1048576.,
            total as f64 / 1048576.
        ),
        users: value("users ").map(|n| n.to_string()).unwrap_or_default(),
        failed: false,
    })
}
fn sample_command() -> String {
    format!("sh -c '{}'", SAMPLE.replace('\'', "'\\''"))
}
async fn sample(session: &Handle<Verifier>) -> Option<ffi::SystemInfo> {
    let mut channel = session.channel_open_session().await.ok()?;
    channel.exec(true, sample_command()).await.ok()?;
    let mut data = vec![];
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data: chunk } => {
                if data.len() + chunk.len() > 4096 {
                    return None;
                }
                data.extend_from_slice(&chunk)
            }
            ChannelMsg::Eof | ChannelMsg::Close => break,
            ChannelMsg::Failure => return None,
            _ => {}
        }
    }
    parse(std::str::from_utf8(&data).ok()?)
}
pub async fn run(session: &Handle<Verifier>, link: &Link) {
    let remote = &link.remote;
    let mut selected = remote.selected.subscribe();
    loop {
        if !*selected.borrow_and_update() {
            if selected.changed().await.is_err() {
                return;
            }
            continue;
        }
        let value = tokio::select! {
            _=selected.changed()=>continue,
            v=timeout(Duration::from_secs(6),sample(session))=>v.ok().flatten(),
        };
        let delay = if value.is_some() { 4 } else { 30 };
        *remote.system.lock().unwrap() = value.unwrap_or_else(|| ffi::SystemInfo {
            failed: true,
            ..Default::default()
        });
        #[cfg(test)]
        link.changed.notify_one();
        ffi::wake();
        tokio::select! {_=selected.changed()=>{},_=sleep(Duration::from_secs(delay))=>{}}
    }
}
impl Core {
    pub fn system(&self) -> ffi::SystemInfo {
        self.link.remote.system.lock().unwrap().clone()
    }
    pub fn set_active(&self, active: bool) {
        self.link.remote.selected.send_if_modified(|current| {
            if *current == active {
                return false;
            }
            *current = active;
            true
        });
    }
}
#[test]
fn aggregate_counts_exclude_guest_and_use_available() {
    let input = "cpu 100 20 30 500 10 0 5 3 0 0\ncpu 200 40 60 900 20 0 10 6 80 0\nMemTotal: 4194304 kB\nMemAvailable: 1048576 kB\nusers 3";
    let stats = parse(input).unwrap();
    assert!(stats.cpu == "28%" && stats.memory == "3.0 / 4.0 GiB (75%)" && stats.users == "3");
    assert!(parse("cpu 1").is_none());
    assert!(parse(&input.replace("1048576", "9999999")).is_none());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires fish and Linux procfs"]
fn local_fish() {
    let output = std::process::Command::new("fish")
        .args(["--no-config", "-c", &sample_command()])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(parse(std::str::from_utf8(&output.stdout).unwrap()).is_some());
}
