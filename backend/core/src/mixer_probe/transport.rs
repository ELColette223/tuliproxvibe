use super::{MixerProbeError, MixerProbeRedirectFailure as RedirectFailure};
use crate::utils::network::request::{is_https_downgrade, is_public_ip, lookup_socket_addrs, same_origin};
use reqwest::{header, Client, Response, StatusCode, Url};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

type DestinationPolicy = dyn Fn(&Url) -> bool + Send + Sync;

struct PinnedResolver {
    host: String,
    addresses: Vec<SocketAddr>,
}

impl reqwest::dns::Resolve for PinnedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let result = if name.as_str().eq_ignore_ascii_case(&self.host) {
            Ok(Box::new(self.addresses.clone().into_iter()) as reqwest::dns::Addrs)
        } else {
            Err(Box::new(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "unpinned probe host")) as _)
        };
        Box::pin(std::future::ready(result))
    }
}

#[derive(Clone, Default)]
pub(super) struct MixerProbeTransport {
    pub(super) user_agent: Option<header::HeaderValue>,
    pub(super) destination_allowed: Option<Arc<DestinationPolicy>>,
    pub(super) credentials: Option<Arc<(String, String)>>,
}

impl MixerProbeTransport {
    pub(super) async fn open(&self, mut url: Url, max_redirects: u16) -> Result<(Response, u16), MixerProbeError> {
        url.set_fragment(None);
        let admitted = url.clone();
        let mut clients: Vec<(url::Origin, Client)> = Vec::new();
        let mut visited = vec![url.clone()];
        for redirects in 0..=max_redirects {
            let external = !same_origin(&admitted, &url);
            if self.destination_allowed.as_ref().is_some_and(|allowed| !allowed(&url)) {
                return Err(MixerProbeError::Redirect(RedirectFailure::DestinationPolicy));
            }
            if external && self.carries_admitted_credentials(&url) {
                return Err(MixerProbeError::Redirect(RedirectFailure::CredentialEcho));
            }
            let origin = url.origin();
            let client = if let Some((_, client)) = clients.iter().find(|(cached, _)| *cached == origin) {
                client.clone()
            } else {
                let client = pinned_client(&url, external).await?;
                clients.push((origin, client.clone()));
                client
            };
            // No input/default headers, cookie store, or automatic Referer. Only these
            // explicitly selected headers are sent, even when the CDN changes origin.
            // Live playback does not seek. A range here can select a different upstream route
            // or be refused outright, so enforce byte budgets at the reader instead.
            let mut request = client.get(url.clone()).header(header::ACCEPT_ENCODING, "identity");
            if let Some(agent) = &self.user_agent {
                request = request.header(header::USER_AGENT, agent);
            }
            let response = request.send().await.map_err(|err| request_error(&err, MixerProbeError::Request))?;
            let status = response.status();
            if status.is_success() {
                return Ok((response, redirects));
            }
            if !matches!(
                status,
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            ) {
                return Err(MixerProbeError::HttpStatus(status.as_u16()));
            }
            if redirects == max_redirects {
                return Err(MixerProbeError::Redirect(RedirectFailure::LimitReached));
            }
            let mut locations = response.headers().get_all(header::LOCATION).iter();
            let location = locations.next().ok_or(MixerProbeError::Redirect(RedirectFailure::MissingLocation))?;
            if locations.next().is_some() {
                return Err(MixerProbeError::Redirect(RedirectFailure::MultipleLocations));
            }
            let location =
                location.to_str().map_err(|_| MixerProbeError::Redirect(RedirectFailure::InvalidLocation))?;
            if location.trim().is_empty() {
                return Err(MixerProbeError::Redirect(RedirectFailure::InvalidLocation));
            }
            let next = redirect_target(&url, location)?;
            if visited.contains(&next) {
                return Err(MixerProbeError::Redirect(RedirectFailure::LoopDetected));
            }
            visited.push(next.clone());
            url = next;
        }
        Err(MixerProbeError::Redirect(RedirectFailure::LimitReached))
    }

    fn carries_admitted_credentials(&self, url: &Url) -> bool {
        let Some(credentials) = &self.credentials else { return false };
        let (username, password) = credentials.as_ref();
        // The provider may mint a fresh signed CDN path/query. Do not forward the
        // admitted account itself if Location explicitly echoes it in Xtream form.
        // Decode percent-encoded path bytes without treating '+' as a space.
        let encoded = url.path().replace('+', "%2B").replace('&', "%26").replace('=', "%3D");
        let account_path = format!("/{username}/{password}");
        if url::form_urlencoded::parse(encoded.as_bytes()).next().is_some_and(|(path, _)| {
            path.match_indices(&account_path)
                .any(|(index, matched)| matches!(path.as_bytes().get(index + matched.len()), None | Some(b'/')))
        }) {
            return true;
        }
        url.query_pairs().any(|(key, value)| {
            (key.eq_ignore_ascii_case("username") && value == username.as_str()) || value == password.as_str()
        })
    }
}

fn redirect_target(from: &Url, location: &str) -> Result<Url, MixerProbeError> {
    let mut to = from.join(location).map_err(|_| MixerProbeError::Redirect(RedirectFailure::InvalidLocation))?;
    if !valid_url(&to) {
        return Err(MixerProbeError::Redirect(RedirectFailure::InvalidDestination));
    }
    if is_https_downgrade(from, &to) {
        return Err(MixerProbeError::Redirect(RedirectFailure::HttpsDowngrade));
    }
    to.set_fragment(None);
    Ok(to)
}

fn valid_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(super) fn request_error(err: &reqwest::Error, fallback: MixerProbeError) -> MixerProbeError {
    if err.is_timeout() {
        MixerProbeError::Timeout
    } else {
        fallback
    }
}

async fn pinned_client(url: &Url, external: bool) -> Result<Client, MixerProbeError> {
    if !valid_url(url) {
        return Err(MixerProbeError::UnsupportedScheme);
    }
    let host = url.host().ok_or(MixerProbeError::UnsupportedScheme)?;
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .http1_only()
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd();
    match host {
        url::Host::Domain(name) => {
            let port = url.port_or_known_default().ok_or(MixerProbeError::UnsupportedScheme)?;
            let addresses = lookup_socket_addrs(name, port).await.map_err(|_| MixerProbeError::Request)?;
            if addresses.is_empty() {
                return Err(MixerProbeError::Request);
            }
            if external && addresses.iter().any(|addr| !public_redirect_ip(addr.ip())) {
                return Err(MixerProbeError::Redirect(RedirectFailure::NonPublicAddress));
            }
            // Exactly these addresses reach the connector; no second DNS lookup or
            // change to the URL host used by HTTP Host and TLS verification/SNI.
            builder = builder.dns_resolver(Arc::new(PinnedResolver { host: name.to_owned(), addresses }));
        }
        url::Host::Ipv4(ip) if external && !public_redirect_ip(ip.into()) => {
            return Err(MixerProbeError::Redirect(RedirectFailure::NonPublicAddress));
        }
        url::Host::Ipv6(ip) if external && !public_redirect_ip(ip.into()) => {
            return Err(MixerProbeError::Redirect(RedirectFailure::NonPublicAddress));
        }
        _ => (),
    }
    builder.build().map_err(|_| MixerProbeError::Request)
}

fn public_redirect_ip(ip: IpAddr) -> bool {
    is_public_ip(ip)
        && match ip {
            IpAddr::V4(ip) => !matches!(ip.octets(), [192, 0, 0, _] | [192, 88, 99, _] | [168, 63, 129, 16]),
            // Only global unicast; conservatively exclude transition/special-use ranges.
            IpAddr::V6(ip) => matches!(ip.segments(), [first, second, ..]
            if (0x2000..0x4000).contains(&first)
                && !(first == 0x2001 && second < 0x0200)
                && !matches!(first, 0x2002 | 0x3fff)),
        }
}

#[cfg(test)]
mod mixer_probe_tests {
    use super::*;

    #[test]
    fn rejects_downgrade_url_userinfo_and_credential_echo_but_allows_signed_cdn_locations() {
        let from: Url = "https://provider.invalid/live/fixture-user/fixture-pass/123.ts".parse().unwrap();
        for (location, reason) in [
            ("http://provider.invalid/x", RedirectFailure::HttpsDowngrade),
            ("https://user:pass@cdn.invalid/x", RedirectFailure::InvalidDestination),
            ("file:///tmp/fixture", RedirectFailure::InvalidDestination),
        ] {
            assert_eq!(redirect_target(&from, location), Err(MixerProbeError::Redirect(reason)));
        }
        let transport = MixerProbeTransport {
            credentials: Some(Arc::new(("fixture-user".to_owned(), "fixture-pass".to_owned()))),
            ..Default::default()
        };
        for location in [
            "//cdn.invalid/live/%66ixture-user/%66ixture-pass/123.ts",
            "https://cdn.invalid/media?password=fixture-pass",
        ] {
            assert!(transport.carries_admitted_credentials(&redirect_target(&from, location).unwrap()));
        }
        let signed = redirect_target(&from, "//cdn.invalid/media?token=fixture-signature#discard").unwrap();
        assert_eq!(signed.as_str(), "https://cdn.invalid/media?token=fixture-signature");
        assert!(!transport.carries_admitted_credentials(&signed));
    }

    #[tokio::test]
    async fn resolver_only_returns_the_pinned_dns_answers() {
        use reqwest::dns::Resolve;
        let addresses = vec!["8.8.8.8:80".parse().unwrap(), "[2606:4700::1111]:80".parse().unwrap()];
        let resolver = PinnedResolver { host: "fixture.invalid".into(), addresses: addresses.clone() };
        let answer: Vec<_> = resolver.resolve("fixture.invalid".parse().unwrap()).await.unwrap().collect();
        assert_eq!(answer, addresses);
        assert!(resolver.resolve("localhost".parse().unwrap()).await.is_err());
    }
}
