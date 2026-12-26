//! Agentless monitoring. One fixed script reads /proc and friends; parsing happens here.
//! `None` always means "unavailable" and is never turned into zero.

use crate::{
    error::{AppError, Result},
    models::now,
    ssh::{
        SessionManager,
        session::{Core, SessionState},
    },
};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub const SCRIPT: &str = r#"LC_ALL=C; export LC_ALL
exec 2>/dev/null
echo @@uname; uname -s; uname -r; uname -m
echo @@host; hostname || uname -n
echo @@os; cat /etc/os-release || { command -v sw_vers >/dev/null && printf 'PRETTY_NAME="%s %s"\n' "$(sw_vers -productName)" "$(sw_vers -productVersion)"; }
echo @@stat; grep '^cpu' /proc/stat
echo @@mem; cat /proc/meminfo
echo @@load; cat /proc/loadavg
echo @@uptime; cat /proc/uptime
echo @@net; cat /proc/net/dev
echo @@df; df -PkT || df -Pk
echo @@procs; set -- /proc/[0-9]*; [ -d "$1" ] && echo $#
echo @@temp
for h in /sys/class/hwmon/hwmon*; do [ -r "$h/temp1_input" ] && echo "$(cat "$h/name") $(cat "$h/temp1_input")"; done
for z in /sys/class/thermal/thermal_zone*; do [ -r "$z/temp" ] && echo "$(cat "$z/type") $(cat "$z/temp")"; done
echo @@end
"#;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    pub filesystem: String,
    pub fs_type: Option<String>,
    pub mount: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub total: u64,
    pub used: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub ts: i64,
    pub hostname: Option<String>,
    pub os: Option<String>,
    pub system: Option<String>,
    pub kernel: Option<String>,
    pub arch: Option<String>,
    pub cores: Option<u32>,
    pub cpu: Option<f64>,
    pub memory: Option<Usage>,
    pub swap: Option<Usage>,
    pub disks: Option<Vec<Disk>>,
    pub load: Option<[f64; 3]>,
    pub uptime: Option<f64>,
    pub processes: Option<u32>,
    pub temperature: Option<f64>,
    /// Bytes per second, known from the second sample on.
    pub net_rx: Option<f64>,
    pub net_tx: Option<f64>,
}

/// Counters needed to turn the next sample into rates.
#[derive(Debug, Clone, Default)]
pub struct Counters {
    cpu: Option<(u64, u64)>,
    net: Option<(u64, u64)>,
    uptime: Option<f64>,
}

fn sections(text: &str) -> HashMap<&str, Vec<&str>> {
    let mut map: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current = "";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("@@") {
            current = name;
        } else if !line.trim().is_empty() {
            map.entry(current).or_default().push(line);
        }
    }
    map
}

fn parse_disks(lines: &[&str]) -> Option<Vec<Disk>> {
    const PSEUDO: &[&str] =
        &["tmpfs", "devtmpfs", "squashfs", "overlay", "efivarfs", "devfs", "autofs", "ramfs", "iso9660"];
    let (header, rows) = lines.split_first()?;
    let typed = header.split_whitespace().nth(1) == Some("Type");
    let disks = rows
        .iter()
        .filter_map(|row| {
            let f: Vec<&str> = row.split_whitespace().collect();
            // Mount points may contain spaces, so columns are located around the "NN%" one.
            let pct = f.iter().rposition(|c| c.ends_with('%') && c.trim_end_matches('%').parse::<u32>().is_ok())?;
            let need = if typed { 5 } else { 4 };
            if pct < need || pct + 1 >= f.len() {
                return None;
            }
            let fs_type = typed.then(|| f[pct - 4].to_string());
            let name_end = pct - if typed { 4 } else { 3 };
            let filesystem = f[..name_end].join(" ");
            let mount = f[pct + 1..].join(" ");
            let total: u64 = f[pct - 3].parse().ok()?;
            let hidden = fs_type.as_deref().is_some_and(|t| PSEUDO.contains(&t))
                || PSEUDO.contains(&filesystem.as_str())
                || total == 0
                || ["/snap/", "/System/Volumes/", "/var/lib/docker/", "/run/"].iter().any(|p| mount.starts_with(p));
            (!hidden).then_some(Disk {
                filesystem,
                fs_type,
                mount,
                total: total * 1024,
                used: f[pct - 2].parse::<u64>().ok()? * 1024,
                available: f[pct - 1].parse::<u64>().ok()? * 1024,
            })
        })
        .collect();
    Some(disks)
}

fn parse_temperature(lines: &[&str]) -> Option<f64> {
    let read: Vec<(&str, f64)> = lines
        .iter()
        .filter_map(|l| {
            let (name, value) = l.rsplit_once(' ')?;
            let c = value.parse::<f64>().ok()? / 1000.0;
            (c > 0.0 && c < 150.0).then_some((name, c))
        })
        .collect();
    const CPU: &[&str] = &["coretemp", "k10temp", "zenpower", "cpu", "x86_pkg_temp", "soc"];
    CPU.iter().find_map(|want| read.iter().find(|(n, _)| n.to_lowercase().starts_with(want))).map(|(_, c)| *c)
}

pub fn parse(text: &str, prev: &Counters) -> Result<(Sample, Counters)> {
    let s = sections(text);
    if !text.contains("@@end") {
        return Err(AppError::remote("The server returned an incomplete monitoring sample"));
    }
    let get = |k: &str| s.get(k).map(Vec::as_slice).unwrap_or(&[]);
    let line = |k: &str, n: usize| get(k).get(n).map(|l| l.trim().to_string());
    let mut out = Sample { ts: now(), hostname: line("host", 0), ..Default::default() };
    let mut next = Counters::default();
    out.system = line("uname", 0);
    out.kernel = line("uname", 1);
    out.arch = line("uname", 2);
    let os = |key: &str| get("os").iter().find_map(|l| l.strip_prefix(key)).map(|v| v.trim_matches('"').to_string());
    out.os = os("PRETTY_NAME=").or_else(|| os("NAME="));

    out.uptime = get("uptime").first().and_then(|l| l.split_whitespace().next()?.parse().ok());
    next.uptime = out.uptime;
    let elapsed = match (out.uptime, prev.uptime) {
        // A smaller uptime means the server restarted, so the old counters do not apply.
        (Some(a), Some(b)) if a > b => Some(a - b),
        _ => None,
    };

    let stat = get("stat");
    let cores = stat.iter().filter(|l| l.starts_with("cpu") && !l.starts_with("cpu ")).count();
    out.cores = (cores > 0).then_some(cores as u32);
    if let Some(l) = stat.iter().find(|l| l.starts_with("cpu ")) {
        // guest and guest_nice are already counted in user and nice.
        let v: Vec<u64> = l.split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 4 {
            let total: u64 = v.iter().sum();
            let idle = v[3] + v.get(4).copied().unwrap_or(0);
            next.cpu = Some((total, idle));
            if let (Some((pt, pi)), Some(_)) = (prev.cpu, elapsed)
                && total > pt
            {
                let busy = (total - pt).saturating_sub(idle.saturating_sub(pi));
                out.cpu = Some((busy as f64 / (total - pt) as f64 * 100.0).clamp(0.0, 100.0));
            }
        }
    }

    let mem: HashMap<&str, u64> = get("mem")
        .iter()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k, v.split_whitespace().next()?.parse::<u64>().ok()? * 1024))
        })
        .collect();
    out.memory = mem.get("MemTotal").and_then(|&total| {
        let free = mem.get("MemAvailable").copied().or_else(|| {
            Some(mem.get("MemFree")? + mem.get("Buffers").unwrap_or(&0) + mem.get("Cached").unwrap_or(&0))
        })?;
        Some(Usage { total, used: total.saturating_sub(free) })
    });
    out.swap = mem
        .get("SwapTotal")
        .and_then(|&total| Some(Usage { total, used: total.saturating_sub(*mem.get("SwapFree")?) }));

    out.load = get("load").first().and_then(|l| {
        let v: Vec<f64> = l.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
        v.try_into().ok()
    });
    out.processes = line("procs", 0).and_then(|l| l.parse().ok());
    out.disks = parse_disks(get("df"));
    out.temperature = parse_temperature(get("temp"));

    let mut net: Option<(u64, u64)> = None;
    for l in get("net") {
        let Some((name, rest)) = l.split_once(':') else { continue };
        let name = name.trim();
        if ["lo", "veth", "docker", "br-", "virbr", "cni", "flannel", "podman"].iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let v: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 9 {
            let (rx, tx) = net.unwrap_or_default();
            net = Some((rx + v[0], tx + v[8]));
        }
    }
    next.net = net;
    if let (Some((rx, tx)), Some((prx, ptx)), Some(dt)) = (net, prev.net, elapsed)
        && rx >= prx
        && tx >= ptx
    {
        out.net_rx = Some((rx - prx) as f64 / dt);
        out.net_tx = Some((tx - ptx) as f64 / dt);
    }
    Ok((out, next))
}

struct Watch {
    viewers: usize,
    cancel: CancellationToken,
    history: Arc<Mutex<VecDeque<Sample>>>,
}

pub struct Monitor {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    watches: Mutex<HashMap<String, Watch>>,
}

const HISTORY: usize = 720;

/// Fires once after three samples in a row above the limit, and re-arms five points below it.
#[derive(Default)]
struct Alarm {
    over: u8,
    fired: bool,
}

impl Alarm {
    fn update(&mut self, value: Option<f64>, limit: f64) -> bool {
        let Some(v) = value else { return false };
        if v >= limit {
            self.over = self.over.saturating_add(1);
            if self.over >= 3 && !self.fired {
                self.fired = true;
                return true;
            }
        } else {
            self.over = 0;
            if v < limit - 5.0 {
                self.fired = false;
            }
        }
        false
    }
}

fn percent(u: &Usage) -> Option<f64> {
    (u.total > 0).then_some(u.used as f64 / u.total as f64 * 100.0)
}

impl Monitor {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>) -> Arc<Self> {
        Arc::new(Self { core, sessions, watches: Mutex::default() })
    }

    /// Several views may watch one server; they share a single poller.
    pub fn start(self: &Arc<Self>, id: &str) -> Result<()> {
        self.sessions.get(id)?;
        let mut watches = self.watches.lock().unwrap();
        if let Some(w) = watches.get_mut(id) {
            w.viewers += 1;
            return Ok(());
        }
        let watch = Watch { viewers: 1, cancel: CancellationToken::new(), history: Arc::default() };
        let (me, id2, cancel, history) = (self.clone(), id.to_string(), watch.cancel.clone(), watch.history.clone());
        tokio::spawn(async move {
            tokio::select! {
                _ = me.poll(&id2, &history) => {}
                _ = cancel.cancelled() => {}
            }
        });
        watches.insert(id.into(), watch);
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        let mut watches = self.watches.lock().unwrap();
        if let Some(w) = watches.get_mut(id) {
            w.viewers -= 1;
            if w.viewers == 0 {
                w.cancel.cancel();
                watches.remove(id);
            }
        }
    }

    pub fn history(&self, id: &str) -> Vec<Sample> {
        self.watches
            .lock()
            .unwrap()
            .get(id)
            .map(|w| w.history.lock().unwrap().iter().cloned().collect())
            .unwrap_or_default()
    }

    async fn poll(&self, id: &str, history: &Mutex<VecDeque<Sample>>) {
        let mut counters = Counters::default();
        let mut alarms: [Alarm; 3] = Default::default();
        let mut first = true;
        loop {
            let settings = self.core.db.settings();
            // The second sample comes quickly so rates appear without a full interval of waiting.
            let mut wait = Duration::from_secs(settings.monitor_interval_secs.into());
            let session = self.sessions.get(id).ok().filter(|s| s.state() == SessionState::Connected);
            if let Some(session) = session {
                let result = match session.exec_script(SCRIPT).await {
                    Ok(out) => parse(&out.text(), &counters),
                    Err(e) => Err(e),
                };
                match result {
                    Ok((sample, next)) => {
                        counters = next;
                        if first {
                            wait = Duration::from_secs(1);
                            first = false;
                        }
                        self.core.emit("monitor-sample", json!({ "id": id, "sample": sample }));
                        if settings.alerts_enabled {
                            self.alerts(&session.profile.name, id, &sample, &mut alarms, &settings);
                        }
                        if settings.monitor_store && session.saved {
                            let text = serde_json::to_string(&sample).unwrap_or_default();
                            if let Err(e) = self.core.db.add_metric(id, sample.ts, &text) {
                                log::warn!("could not store a metric: {e}");
                            }
                        }
                        let mut h = history.lock().unwrap();
                        if h.len() >= HISTORY {
                            h.pop_front();
                        }
                        h.push_back(sample);
                    }
                    Err(e) => {
                        self.core.emit("monitor-error", json!({ "id": id, "message": e.message }));
                        wait = wait.max(Duration::from_secs(10));
                    }
                }
            } else {
                counters = Counters::default();
            }
            tokio::time::sleep(wait).await;
        }
    }

    fn alerts(&self, name: &str, id: &str, s: &Sample, alarms: &mut [Alarm; 3], cfg: &crate::settings::Settings) {
        let disk = s
            .disks
            .iter()
            .flatten()
            .filter_map(|d| percent(&Usage { total: d.used + d.available, used: d.used }))
            .reduce(f64::max);
        let values = [
            ("CPU", s.cpu, cfg.alert_cpu),
            ("Memory", s.memory.as_ref().and_then(percent), cfg.alert_memory),
            ("Disk", disk, cfg.alert_disk),
        ];
        for (alarm, (metric, value, limit)) in alarms.iter_mut().zip(values) {
            if alarm.update(value, limit.into()) {
                let message = format!("{name}: {metric} is at {:.0}% (limit {limit}%)", value.unwrap_or_default());
                self.core.emit("monitor-alert", json!({ "id": id, "metric": metric, "message": message }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: &str = include_str!("../tests/fixtures/monitor-linux.txt");

    #[test]
    fn linux_sample_and_rates() {
        let (a, c) = parse(LINUX, &Counters::default()).unwrap();
        assert_eq!(a.os.as_deref(), Some("Fedora Linux 43 (Server Edition)"));
        assert_eq!(a.cores, Some(2));
        assert_eq!((a.cpu, a.net_rx), (None, None), "rates are unknown, not zero, in the first sample");
        assert_eq!(a.memory, Some(Usage { total: 8_000_000 * 1024, used: 2_000_000 * 1024 }));
        assert_eq!(a.swap, Some(Usage { total: 0, used: 0 }));
        assert_eq!(a.load, Some([0.5, 0.25, 0.1]));
        assert_eq!(a.temperature, Some(47.0));
        let d = a.disks.unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[1].mount, "/mnt/my disk");

        let later = LINUX
            .replace("cpu  100 0 100 800 0 0 0 0", "cpu  150 0 150 900 0 0 0 0")
            .replace("1000.00 1900.00", "1010.00 1910.00")
            .replace("eth0: 1000 ", "eth0: 21000 ");
        let (b, _) = parse(&later, &c).unwrap();
        assert_eq!(b.cpu, Some(50.0));
        assert_eq!((b.net_rx, b.net_tx), (Some(2000.0), Some(0.0)));
        // After a reboot the counters restart.
        let (r, _) = parse(&later.replace("1010.00", "5.00"), &c).unwrap();
        assert_eq!((r.cpu, r.net_rx), (None, None));
    }

    #[test]
    fn missing_sources_are_unavailable() {
        let text = "@@uname\nDarwin\n25.0\narm64\n@@host\nmac\n@@stat\n@@mem\n@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1 1000 500 500 50% /\n@@procs\n@@temp\n@@end\n";
        let (s, _) = parse(text, &Counters::default()).unwrap();
        assert!(s.memory.is_none() && s.swap.is_none() && s.cores.is_none() && s.load.is_none());
        assert!(s.processes.is_none() && s.temperature.is_none() && s.net_rx.is_none());
        assert_eq!(s.disks.unwrap()[0].used, 500 * 1024);
        assert!(parse("@@uname\nLinux", &Counters::default()).is_err());
    }

    #[test]
    fn alarms_need_a_sustained_breach() {
        let mut a = Alarm::default();
        let seq = [95.0, 95.0, 50.0, 95.0, 95.0, 95.0, 95.0, 88.0, 95.0, 95.0, 95.0, 10.0, 95.0, 95.0, 95.0];
        let fired: Vec<usize> =
            seq.iter().enumerate().filter(|(_, v)| a.update(Some(**v), 90.0)).map(|(i, _)| i).collect();
        assert_eq!(fired, [5, 14]);
        assert!(!a.update(None, 90.0));
    }
}
