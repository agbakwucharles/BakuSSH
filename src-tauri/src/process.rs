//! Remote process list and signals.

use crate::{
    error::{AppError, Result},
    ssh::{Cmd, Session},
};
use serde::Serialize;
use std::{collections::HashMap, sync::Mutex};

// Long user names need `user:32`. It is tried on one process first, because BSD ps rejects it but still prints rows.
const SCRIPT: &str = r#"LC_ALL=C; export LC_ALL
F=stat=,pcpu=,pmem=,rss=,etime=,args=
echo @@ps
U=user; ps -o user:32= -p $$ >/dev/null 2>&1 && U=user:32
ps -axo pid=,ppid=,$U=,$F 2>/dev/null || { echo @@busybox; ps -o pid,ppid,user,stat,rss,etime,args; }
echo @@tick; getconf CLK_TCK 2>/dev/null; cut -d' ' -f1 /proc/uptime 2>/dev/null
echo @@stat; cat /proc/[0-9]*/stat 2>/dev/null
exit 0
"#;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub state: String,
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
    pub rss: Option<u64>,
    pub elapsed: String,
    pub command: String,
}

/// CPU ticks per process at an uptime, used to work out current usage between refreshes.
#[derive(Default, Clone)]
pub struct Ticks {
    uptime: f64,
    by_pid: HashMap<u32, (u64, u64)>,
}

#[derive(Default)]
pub struct ProcessCache(Mutex<HashMap<String, Ticks>>);

fn take<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let s = rest.trim_start();
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    let (word, tail) = s.split_at(end);
    *rest = tail;
    (!word.is_empty()).then_some(word)
}

fn parse_ticks(lines: &str) -> Ticks {
    let (head, stats) = lines.split_once("@@stat").unwrap_or((lines, ""));
    let mut head = head.lines().filter(|l| !l.trim().is_empty());
    let hz: f64 = head.next().and_then(|l| l.trim().parse().ok()).unwrap_or(100.0);
    let uptime: f64 = head.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0.0);
    let mut by_pid = HashMap::new();
    for l in stats.lines() {
        // The command name is in parentheses and may itself contain spaces or parentheses.
        let (Some(open), Some(close)) = (l.find(" ("), l.rfind(')')) else { continue };
        let f: Vec<&str> = l[close + 1..].split_whitespace().collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok());
        if let (Ok(pid), Some(u), Some(s), Some(start)) = (l[..open].parse(), num(11), num(12), num(19)) {
            by_pid.insert(pid, (start, u + s));
        }
    }
    Ticks { uptime: uptime * hz, by_pid }
}

pub fn parse(text: &str, prev: Option<&Ticks>) -> (Vec<Process>, Ticks) {
    let (ps, rest) = text.split_once("@@tick\n").unwrap_or((text, ""));
    let ticks = parse_ticks(rest);
    let busybox = ps.contains("@@busybox");
    let mut out = Vec::new();
    for line in ps.lines().filter(|l| !l.starts_with("@@")) {
        let mut r = line;
        let row = (|| {
            let pid = take(&mut r)?.parse().ok()?;
            let ppid = take(&mut r)?.parse().ok()?;
            let user = take(&mut r)?.to_string();
            let state = take(&mut r)?.to_string();
            let (cpu, memory) =
                if busybox { (None, None) } else { (take(&mut r)?.parse().ok(), take(&mut r)?.parse().ok()) };
            let rss = take(&mut r)?;
            Some(Process {
                pid,
                ppid,
                user,
                state,
                cpu,
                memory,
                rss: rss.parse::<u64>().ok().map(|k| k * 1024),
                elapsed: take(&mut r)?.to_string(),
                command: r.trim().to_string(),
            })
        })();
        if let Some(mut p) = row {
            // `ps` reports a lifetime average; replace it once two readings are available.
            if let (Some(prev), Some(&(start, t))) = (prev, ticks.by_pid.get(&p.pid))
                && let Some(&(pstart, pt)) = prev.by_pid.get(&p.pid)
                && pstart == start
                && ticks.uptime > prev.uptime
            {
                p.cpu = Some(((t.saturating_sub(pt)) as f64 / (ticks.uptime - prev.uptime) * 1000.0).round() / 10.0);
            }
            out.push(p);
        }
    }
    (out, ticks)
}

pub async fn list(s: &Session, cache: &ProcessCache) -> Result<Vec<Process>> {
    let text = s.exec_script(SCRIPT).await?.check()?.text();
    let prev = cache.0.lock().unwrap().get(&s.id).cloned();
    let (list, ticks) = parse(&text, prev.as_ref());
    if list.is_empty() {
        return Err(AppError::remote("The server did not return a process list"));
    }
    cache.0.lock().unwrap().insert(s.id.clone(), ticks);
    Ok(list)
}

pub fn kill_cmd(pid: u32, signal: &str) -> Result<Cmd> {
    if pid <= 1 {
        return Err(AppError::validation("This process cannot be signalled"));
    }
    let signal = match signal {
        "TERM" => "TERM",
        "KILL" => "KILL",
        "INT" => "INT",
        "HUP" => "HUP",
        "STOP" => "STOP",
        "CONT" => "CONT",
        _ => return Err(AppError::validation("Unsupported signal")),
    };
    Cmd::new("kill").lit("-s").lit(signal).arg(&pid.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_and_computes_current_cpu() {
        let a = "@@ps\n    1     0 root  Ss  0.1  0.2 12000 1-02:03:04 /sbin/init splash\n  42     1 a_long_user_name R 90.0 1.5 2048 00:05 node my app.js --x=\"1 2\"\n@@tick\n100\n1000.0\n@@stat\n42 (no) de) R 1 1 1 0 -1 0 0 0 0 0 100 50 0 0 20 0 1 0 5000 0 0\n";
        let (list, t) = parse(a, None);
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].command, "node my app.js --x=\"1 2\"");
        assert_eq!((list[1].cpu, list[1].rss), (Some(90.0), Some(2048 * 1024)));
        let b = a.replace("1000.0", "1002.0").replace("100 50 0", "150 100 0");
        assert_eq!(parse(&b, Some(&t)).0[1].cpu, Some(50.0));
        // A reused process id must not inherit the old counters.
        assert_eq!(parse(&b.replace(" 5000 ", " 9000 "), Some(&t)).0[1].cpu, Some(90.0));
    }

    #[test]
    fn busybox_has_no_cpu_column() {
        let (l, _) = parse(
            "@@ps\n@@busybox\nPID PPID USER STAT RSS ELAPSED COMMAND\n7 1 root S 400 0:10 sh -c x\n@@tick\n",
            None,
        );
        assert_eq!((l[0].pid, l[0].cpu, l[0].command.as_str()), (7, None, "sh -c x"));
    }

    #[test]
    fn signals_are_restricted() {
        assert!(kill_cmd(1, "TERM").is_err());
        assert!(kill_cmd(0, "TERM").is_err());
        assert!(kill_cmd(5, "TERM; id").is_err());
        assert_eq!(kill_cmd(5, "KILL").unwrap().as_str(), "kill -s KILL 5");
    }
}
