//! Process-wide admission for outbound DNS work.
//!
//! Per-request timeouts and answer caps do not bound concurrent resolver
//! calls when many torrents announce or bootstrap at once. Tracker, webseed,
//! and DHT bootstrap lookups share this small, non-queuing budget.

use tokio::sync::{Semaphore, SemaphorePermit};

pub(crate) const DNS_LOOKUP_CONCURRENCY: usize = 32;

pub(crate) struct DnsLookupBudget {
    permits: Semaphore,
}

impl DnsLookupBudget {
    const fn new(limit: usize) -> Self {
        Self {
            permits: Semaphore::const_new(limit),
        }
    }

    pub(crate) fn try_acquire(&self) -> Result<SemaphorePermit<'_>, ()> {
        self.permits.try_acquire().map_err(|_| ())
    }
}

static DNS_LOOKUP_BUDGET: DnsLookupBudget = DnsLookupBudget::new(DNS_LOOKUP_CONCURRENCY);

pub(crate) fn try_acquire_dns_lookup() -> Result<SemaphorePermit<'static>, ()> {
    DNS_LOOKUP_BUDGET.try_acquire()
}

#[cfg(test)]
mod tests {
    use super::DnsLookupBudget;

    #[test]
    fn dns_budget_rejects_excess_work_without_a_wait_queue() {
        let budget = DnsLookupBudget::new(2);
        let first = budget.try_acquire().unwrap();
        let second = budget.try_acquire().unwrap();
        assert!(budget.try_acquire().is_err());

        drop(first);
        assert!(budget.try_acquire().is_ok());
        drop(second);
    }
}
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::OnceLock,
    time::Duration,
};
use url::{Host, Url};

struct GuardedDns {
    endpoint: Url,
    client: reqwest::Client,
}
static GUARD: OnceLock<GuardedDns> = OnceLock::new();

fn endpoint(value: &str) -> io::Result<Url> {
    let url = Url::parse(value).map_err(|_| io::Error::other("invalid guarded DNS URL"))?;
    if url.scheme() != "https"
        || !matches!(url.host(), Some(Host::Ipv4(_) | Host::Ipv6(_)))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(io::Error::other(
            "guarded DNS needs a numeric HTTPS endpoint without credentials, query or fragment",
        ));
    }
    Ok(url)
}

/// Configure before starting any engine workers. Resolve the resolver by
/// literal IP, validate TLS, and never fall back to a system DNS broker.
pub fn configure_guarded_dns(value: &str) -> io::Result<()> {
    let endpoint = endpoint(value)?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| io::Error::other("guarded DNS client unavailable"))?;
    GUARD
        .set(GuardedDns { endpoint, client })
        .map_err(|_| io::Error::other("guarded DNS already initialized"))
}

fn answers(raw: &[u8], kind: u64) -> io::Result<Vec<IpAddr>> {
    let body: serde_json::Value =
        serde_json::from_slice(raw).map_err(|_| io::Error::other("invalid DNS response"))?;
    if body["Status"].as_u64() != Some(0) || body["TC"].as_bool() == Some(true) {
        return Err(io::Error::other("DNS query failed"));
    }
    let mut ips = Vec::new();
    for rr in body["Answer"].as_array().into_iter().flatten() {
        if rr["type"].as_u64() != Some(kind) {
            continue;
        }
        let address = rr["data"]
            .as_str()
            .and_then(|s| s.parse::<IpAddr>().ok())
            .ok_or_else(|| io::Error::other("bad DNS address"))?;
        if (kind == 1) != address.is_ipv4() || ips.len() >= 64 {
            return Err(io::Error::other("invalid DNS answer set"));
        }
        ips.push(address);
    }
    Ok(ips)
}
impl GuardedDns {
    async fn query(&self, host: &str, kind: u64) -> io::Result<Vec<IpAddr>> {
        let mut uri = self.endpoint.clone();
        uri.query_pairs_mut()
            .append_pair("name", host)
            .append_pair("type", if kind == 1 { "A" } else { "AAAA" });
        let mut res = self
            .client
            .get(uri)
            .header("accept", "application/dns-json")
            .send()
            .await
            .map_err(|_| io::Error::other("guarded DNS transport failed"))?;
        if !res.status().is_success() {
            return Err(io::Error::other("guarded DNS request rejected"));
        }
        let mut raw = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|_| io::Error::other("incomplete DNS response"))?
        {
            if chunk.len() > 65536 - raw.len() {
                return Err(io::Error::other("oversized DNS response"));
            }
            raw.extend_from_slice(&chunk);
        }
        answers(&raw, kind)
    }
}
pub(crate) async fn resolve(host: &str, port: u16) -> io::Result<std::vec::IntoIter<SocketAddr>> {
    let literal = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = literal.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)].into_iter());
    }
    let Some(guard) = GUARD.get() else {
        return Ok(tokio::net::lookup_host((host, port))
            .await?
            .take(65)
            .collect::<Vec<_>>()
            .into_iter());
    };
    if host.is_empty()
        || host.len() > 253
        || host
            .bytes()
            .any(|c| !c.is_ascii_alphanumeric() && !b".-_".contains(&c))
    {
        return Err(io::Error::other("invalid DNS name"));
    }
    let (v4, v6) = tokio::try_join!(guard.query(host, 1), guard.query(host, 28))?;
    if v4.len() + v6.len() > 64 || v4.is_empty() && v6.is_empty() {
        return Err(io::Error::other("invalid address count"));
    }
    Ok(v4
        .into_iter()
        .chain(v6)
        .map(|ip| SocketAddr::new(ip, port))
        .collect::<Vec<_>>()
        .into_iter())
}

pub(crate) async fn bootstrap(node: &str) -> io::Result<std::vec::IntoIter<SocketAddr>> {
    let (host, port) = node
        .rsplit_once(':')
        .ok_or_else(|| io::Error::other("missing port"))?;
    resolve(
        host,
        port.parse().map_err(|_| io::Error::other("invalid port"))?,
    )
    .await
}

#[cfg(test)]
mod guard_tests {
    use super::*;
    #[test]
    fn resolver_never_needs_bootstrap_dns() {
        for s in [
            "https://dns.invalid/query",
            "http://1.1.1.1/query",
            "https://a:b@1.1.1.1/dns-query",
            "https://1.1.1.1/?secret",
        ] {
            assert!(endpoint(s).is_err());
        }
        assert!(endpoint("https://[2001:db8::1]/query").is_ok());
    }
    #[test]
    fn guarded_answers_check_status_truncation_and_family() {
        let raw=br#"{"Status":0,"Answer":[{"type":5,"data":"example.org"},{"type":1,"data":"192.0.2.1"}]}"#;
        assert_eq!(answers(raw, 1).unwrap().len(), 1);
        assert!(answers(raw, 28).unwrap().is_empty());
        for invalid in [
            r#"{"Status":3}"#,
            r#"{"Status":0,"TC":true}"#,
            r#"{"Status":0,"Answer":[{"type":1,"data":"::1"}]}"#,
        ] {
            assert!(answers(invalid.as_bytes(), 1).is_err());
        }
    }
}
