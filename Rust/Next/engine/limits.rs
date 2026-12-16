use serde_json::Value;
#[derive(Clone)]
pub struct Account {
    pub alias: String,
    pub quota: String,
}

fn window(v: &Value, now: i64) -> Option<String> {
    let used = v["usedPercent"].as_f64()?;
    if !(0.0..=100.0).contains(&used) || v["resetsAt"].as_i64().is_some_and(|s| s <= now) {
        return None;
    }
    let minutes = v["windowDurationMins"].as_u64()?;
    let duration = match minutes {
        0 => return None,
        10080 => "7d".to_string(),
        m if m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}min"),
    };
    Some(format!("{duration} {:.0}%", (100.0 - used).floor()))
}

pub fn quota(data: &Value, now: i64) -> String {
    let snapshot = &data["rateLimits"];
    let labels = ["primary", "secondary"]
        .iter()
        .filter_map(|k| window(&snapshot[*k], now))
        .collect::<Vec<_>>();
    if labels.is_empty() {
        "Cuota sin datos".into()
    } else {
        format!("Libre {}", labels.join(" · "))
    }
}

pub fn header(accounts: &[Account]) -> &str {
    match accounts {
        [single] => &single.quota,
        _ => "",
    }
}
pub fn pane(accounts: &[Account], owner: usize) -> String {
    match accounts.get(owner) {
        None => "Sin cuenta".into(),
        Some(a) if accounts.len() > 1 => format!("{} · {}", a.alias, a.quota),
        _ => String::new(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn remaining() {
        let data = json!({"rateLimits":{"primary":{"usedPercent":30,"windowDurationMins":300,"resetsAt":500},"secondary":{"usedPercent":100,"windowDurationMins":10080}}});
        assert_eq!(quota(&data, 100), "Libre 5h 70% · 7d 0%");
        assert_eq!(quota(&data, 501), "Libre 7d 0%");
    }
    #[test]
    fn never_guess() {
        for v in [
            json!({}),
            json!({"rateLimits":{"primary":{"usedPercent":101,"windowDurationMins":300}}}),
        ] {
            assert_eq!(quota(&v, 100), "Cuota sin datos");
        }
    }
    #[test]
    fn owners() {
        let a = Account {
            alias: "A".into(),
            quota: "Libre 5h 75%".into(),
        };
        let b = Account {
            alias: "B".into(),
            quota: "Libre 5h 5%".into(),
        };
        assert_eq!(header(std::slice::from_ref(&a)), a.quota);
        assert_eq!(pane(std::slice::from_ref(&a), 0), "");
        let accounts = [a, b];
        assert_eq!(header(&accounts), "");
        assert_eq!(pane(&accounts, 1), "B · Libre 5h 5%");
        assert_eq!(pane(&accounts, 0), "A · Libre 5h 75%");
        assert_eq!(pane(&accounts, 9), "Sin cuenta");
    }
}
