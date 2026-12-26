use serde::{Deserialize, Serialize};

/// All user preferences. Unknown fields are ignored and missing ones take defaults, so older
/// and newer exports stay readable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub theme: String,
    pub terminal_font_family: String,
    pub terminal_font_size: u16,
    pub terminal_theme: String,
    pub terminal_scrollback: u32,
    pub terminal_cursor_blink: bool,
    pub copy_on_select: bool,
    pub default_shell: String,
    pub default_port: u16,
    pub default_username: String,
    pub connect_timeout_secs: u32,
    pub keepalive_secs: u32,
    pub reconnect_attempts: u32,
    pub idle_timeout_mins: u32,
    pub monitor_interval_secs: u32,
    pub monitor_store: bool,
    pub monitor_retention_days: u32,
    pub alerts_enabled: bool,
    pub alert_cpu: u8,
    pub alert_memory: u8,
    pub alert_disk: u8,
    pub transfer_concurrency: u8,
    pub transfer_exclusions: Vec<String>,
    pub show_hidden: bool,
    pub notifications: bool,
    pub save_credentials: bool,
    pub log_level: String,
    pub external_editor: String,
    pub keybindings: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            terminal_font_family: "JetBrains Mono, Menlo, Consolas, monospace".into(),
            terminal_font_size: 13,
            terminal_theme: "baku".into(),
            terminal_scrollback: 10_000,
            terminal_cursor_blink: true,
            copy_on_select: false,
            default_shell: String::new(),
            default_port: 22,
            default_username: String::new(),
            connect_timeout_secs: 15,
            keepalive_secs: 30,
            reconnect_attempts: 5,
            idle_timeout_mins: 0,
            monitor_interval_secs: 5,
            monitor_store: false,
            monitor_retention_days: 7,
            alerts_enabled: false,
            alert_cpu: 90,
            alert_memory: 90,
            alert_disk: 90,
            transfer_concurrency: 3,
            transfer_exclusions: vec![],
            show_hidden: false,
            notifications: true,
            save_credentials: true,
            log_level: "info".into(),
            external_editor: String::new(),
            keybindings: Default::default(),
        }
    }
}

impl Settings {
    /// Clamp every number to a range the backend can honour.
    pub fn sanitized(mut self) -> Self {
        fn one_of(v: &mut String, allowed: &[&str]) {
            if !allowed.contains(&v.as_str()) {
                *v = allowed[0].to_string();
            }
        }
        one_of(&mut self.theme, &["dark", "light", "system"]);
        one_of(&mut self.log_level, &["info", "error", "warn", "debug"]);
        self.terminal_font_size = self.terminal_font_size.clamp(8, 32);
        self.terminal_scrollback = self.terminal_scrollback.clamp(100, 200_000);
        self.default_port = self.default_port.max(1);
        self.connect_timeout_secs = self.connect_timeout_secs.clamp(3, 300);
        self.keepalive_secs = self.keepalive_secs.min(3600);
        self.reconnect_attempts = self.reconnect_attempts.min(50);
        self.idle_timeout_mins = self.idle_timeout_mins.min(1440);
        self.monitor_interval_secs = self.monitor_interval_secs.clamp(2, 300);
        self.monitor_retention_days = self.monitor_retention_days.clamp(1, 365);
        self.alert_cpu = self.alert_cpu.clamp(1, 100);
        self.alert_memory = self.alert_memory.clamp(1, 100);
        self.alert_disk = self.alert_disk.clamp(1, 100);
        self.transfer_concurrency = self.transfer_concurrency.clamp(1, 8);
        self.transfer_exclusions.retain(|p| !p.trim().is_empty() && globset::Glob::new(p).is_ok());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_takes_defaults_and_is_clamped() {
        let s: Settings = serde_json::from_str(r#"{"transferConcurrency": 99, "theme":"neon", "x": 1}"#).unwrap();
        let s = s.sanitized();
        assert_eq!(s.transfer_concurrency, 8);
        assert_eq!(s.theme, "dark");
        assert_eq!(s.default_port, 22);
    }
}
