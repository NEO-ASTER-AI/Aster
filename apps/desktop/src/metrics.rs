//! Usage badges deliberately count reported tokens, never guessed plan quotas.
use super::*;

#[derive(Default, Clone, Copy)]
pub struct Summary {
    pub total: Option<i64>,
    pub recent: Option<i64>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn tokens(n: i64) -> String {
    let (divisor, unit) = match n {
        100_000_000.. => (100_000_000., "亿"),
        10_000.. => (10_000., "万"),
        _ => return n.to_string(),
    };
    let rounded = format!("{:.1}", n as f64 / divisor);
    format!("{}{unit}", rounded.trim_end_matches(".0"))
}

async fn sum(host: &Host, since: i64) -> Option<i64> {
    let Reply::Usage(rows) = host
        .call(Call::Usage {
            session: None,
            since,
        })
        .await
        .ok()?
    else {
        return None;
    };
    Some(rows.iter().fold(0_i64, |sum, row| {
        sum.saturating_add(row.input).saturating_add(row.output)
    }))
}

pub async fn read(host: &Host) -> Summary {
    let (total, recent) = tokio::join!(sum(host, 0), sum(host, now().saturating_sub(5 * 3600)));
    Summary { total, recent }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_token_units() {
        for (n, want) in [
            (0, "0"),
            (9_999, "9999"),
            (10_000, "1万"),
            (123_456, "12.3万"),
            (360_000_000, "3.6亿"),
        ] {
            assert_eq!(tokens(n), want);
        }
    }
}
