//! Known servers, and which of them refuse passwords (D-12).

use mail_store::accounts::{Provider, Server, TlsMode};
use url::Host;

use crate::{Error, Result, setup::OAuthProvider};

/// Domains whose mail servers belong to a provider that requires OAuth.
const OAUTH_DOMAINS: &[(&str, Provider)] = &[
    ("gmail.com", Provider::Gmail),
    ("googlemail.com", Provider::Gmail),
    ("google.com", Provider::Gmail),
    ("outlook.com", Provider::Outlook),
    ("office365.com", Provider::Outlook),
    ("office.com", Provider::Outlook),
    ("hotmail.com", Provider::Outlook),
    ("live.com", Provider::Outlook),
];

/// Returns the IMAP and SMTP servers of a provider, or `None` if the user has to enter them.
pub fn preset(provider: Provider) -> Option<(Server, Server)> {
    let (imap, smtp) = match provider {
        Provider::Gmail => ("imap.gmail.com", "smtp.gmail.com"),
        Provider::Outlook => ("outlook.office365.com", "smtp.office365.com"),
        Provider::Gmx => ("imap.gmx.net", "smtp.gmx.net"),
        Provider::Other => return None,
    };
    let server = |host: &str, port, tls| Server {
        host: host.to_owned(),
        port,
        tls,
    };
    Some((
        server(imap, 993, TlsMode::Implicit),
        server(smtp, 587, TlsMode::StartTls),
    ))
}

/// Address domains of the providers that require OAuth. Domains of organizations are missing here,
/// so the interface offers these providers for unknown domains too (D-25).
const OAUTH_ADDRESSES: &[(OAuthProvider, &[&str])] = &[
    (OAuthProvider::Gmail, &["gmail.com", "googlemail.com"]),
    (
        OAuthProvider::Outlook,
        &[
            "outlook.com",
            "outlook.at",
            "outlook.be",
            "outlook.co.id",
            "outlook.co.th",
            "outlook.com.ar",
            "outlook.com.au",
            "outlook.com.br",
            "outlook.com.tr",
            "outlook.com.vn",
            "outlook.cz",
            "outlook.de",
            "outlook.dk",
            "outlook.es",
            "outlook.fr",
            "outlook.ie",
            "outlook.in",
            "outlook.it",
            "outlook.jp",
            "outlook.kr",
            "outlook.my",
            "outlook.ph",
            "outlook.pt",
            "outlook.sa",
            "outlook.sg",
            "hotmail.com",
            "hotmail.be",
            "hotmail.ca",
            "hotmail.ch",
            "hotmail.co.jp",
            "hotmail.co.th",
            "hotmail.co.uk",
            "hotmail.com.ar",
            "hotmail.com.br",
            "hotmail.com.tr",
            "hotmail.de",
            "hotmail.dk",
            "hotmail.es",
            "hotmail.fi",
            "hotmail.fr",
            "hotmail.it",
            "hotmail.nl",
            "hotmail.no",
            "hotmail.se",
            "live.com",
            "live.at",
            "live.be",
            "live.ca",
            "live.cn",
            "live.co.uk",
            "live.com.au",
            "live.com.mx",
            "live.de",
            "live.dk",
            "live.fr",
            "live.ie",
            "live.it",
            "live.jp",
            "live.nl",
            "live.no",
            "live.se",
            "msn.com",
        ],
    ),
];

/// Known providers with a password: address domains, IMAP server, SMTP server.
type Known = (&'static [&'static str], &'static str, (&'static str, u16));

const PASSWORD_ADDRESSES: &[Known] = &[
    (
        &["gmx.net", "gmx.de", "gmx.at", "gmx.ch", "gmx.eu"],
        "imap.gmx.net",
        ("smtp.gmx.net", 587),
    ),
    (
        &["gmx.com", "gmx.us", "gmx.co.uk", "gmx.fr", "gmx.es"],
        "imap.gmx.com",
        ("mail.gmx.com", 587),
    ),
    (
        &["icloud.com", "me.com", "mac.com"],
        "imap.mail.me.com",
        ("smtp.mail.me.com", 587),
    ),
    // Not yahoo.co.jp, which is another company.
    (
        &[
            "yahoo.com",
            "yahoo.ca",
            "yahoo.co.uk",
            "yahoo.de",
            "yahoo.es",
            "yahoo.fr",
            "yahoo.it",
            "rocketmail.com",
            "ymail.com",
        ],
        "imap.mail.yahoo.com",
        ("smtp.mail.yahoo.com", 465),
    ),
    (&["aol.com"], "imap.aol.com", ("smtp.aol.com", 465)),
    (
        &["fastmail.com", "fastmail.fm"],
        "imap.fastmail.com",
        ("smtp.fastmail.com", 465),
    ),
    (&["mail.com"], "imap.mail.com", ("smtp.mail.com", 465)),
    (&["zoho.com"], "imap.zoho.com", ("smtp.zoho.com", 465)),
];

/// How an account can probably be added.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Suggestion {
    OAuth(OAuthProvider),
    Password {
        known: bool,
        imap: Server,
        smtp: Server,
    },
}

/// Recognizes the provider by the domain of a valid address, without asking any server. The names
/// of the servers of an unknown domain are a guess.
pub(crate) fn suggest(email: &str) -> Result<Suggestion> {
    let (_, domain) = email.rsplit_once('@').ok_or(Error::InvalidAddress)?;
    let Ok(Host::Domain(domain)) = Host::parse(domain.trim_end_matches('.')) else {
        return Err(Error::InvalidAddress);
    };
    let domain = domain.as_str();
    for &(provider, domains) in OAUTH_ADDRESSES {
        if domains.contains(&domain) {
            return Ok(Suggestion::OAuth(provider));
        }
    }
    // The domain that every organization gets at Microsoft.
    if domain.ends_with(".onmicrosoft.com") {
        return Ok(Suggestion::OAuth(OAuthProvider::Outlook));
    }
    let server = |host: &str, port| Server {
        host: host.to_owned(),
        port,
        tls: if port == 587 {
            TlsMode::StartTls
        } else {
            TlsMode::Implicit
        },
    };
    let known = PASSWORD_ADDRESSES
        .iter()
        .find(|(domains, ..)| domains.contains(&domain));
    Ok(match known {
        Some(&(_, imap, (smtp, port))) => Suggestion::Password {
            known: true,
            imap: server(imap, 993),
            smtp: server(smtp, port),
        },
        None => Suggestion::Password {
            known: false,
            imap: server(&format!("imap.{domain}"), 993),
            smtp: server(&format!("smtp.{domain}"), 465),
        },
    })
}

/// The provider that an IMAP server entered by the user belongs to. Providers that require OAuth
/// are found by [`check_password_server`].
pub(crate) fn provider_of(host: &str) -> Provider {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    match host.as_str() {
        "imap.gmx.net" | "imap.gmx.com" => Provider::Gmx,
        _ => Provider::Other,
    }
}

pub(crate) fn requires_oauth(provider: Provider) -> bool {
    matches!(provider, Provider::Gmail | Provider::Outlook)
}

/// Brings the host name of a server that the user entered into its canonical form, and refuses
/// servers that must not be used with a password.
pub(crate) fn check_password_server(server: Server) -> Result<Server> {
    let entered = server.host.trim().trim_end_matches('.');
    let host = Host::parse(entered).map_err(|_| Error::InvalidServer)?;
    if server.port == 0 {
        return Err(Error::InvalidServer);
    }
    if let Host::Domain(name) = &host {
        for &(domain, provider) in OAUTH_DOMAINS {
            let rest = name.strip_suffix(domain);
            if rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.')) {
                return Err(Error::OAuthRequired(provider));
            }
        }
    }
    // IPv6 addresses are stored without the brackets that URLs need.
    let host = match host {
        Host::Domain(name) => name,
        Host::Ipv4(address) => address.to_string(),
        Host::Ipv6(address) => address.to_string(),
    };
    Ok(Server { host, ..server })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(host: &str) -> Result<String> {
        let server = Server {
            host: host.to_owned(),
            port: 993,
            tls: TlsMode::Implicit,
        };
        check_password_server(server).map(|server| server.host)
    }

    #[test]
    fn servers_that_require_oauth_are_recognized_in_any_spelling() {
        for (host, provider) in [
            ("imap.gmail.com", Provider::Gmail),
            (" IMAP.Gmail.COM. ", Provider::Gmail),
            ("ｉｍａｐ.gmail.com", Provider::Gmail),
            ("imap%2Egmail.com", Provider::Gmail),
            ("smtp.googlemail.com", Provider::Gmail),
            ("outlook.office365.com", Provider::Outlook),
            ("imap-mail.outlook.com", Provider::Outlook),
            ("smtp.office365.com", Provider::Outlook),
        ] {
            match check(host) {
                Err(Error::OAuthRequired(found)) => assert_eq!(found, provider, "{host}"),
                other => panic!("{host}: {other:?}"),
            }
        }
        for provider in [Provider::Gmail, Provider::Outlook] {
            let (imap, smtp) = preset(provider).unwrap();
            for server in [imap, smtp] {
                let result = check_password_server(server);
                assert!(matches!(result, Err(Error::OAuthRequired(p)) if p == provider));
            }
        }
    }

    #[test]
    fn other_servers_are_accepted_and_normalized() {
        for (host, expected) in [
            ("imap.gmx.net", "imap.gmx.net"),
            (" Mail.Example.COM ", "mail.example.com"),
            ("notgmail.com", "notgmail.com"),
            ("gmail.com.example.org", "gmail.com.example.org"),
            ("münchen.example", "xn--mnchen-3ya.example"),
            ("192.0.2.1", "192.0.2.1"),
            ("[2001:db8::1]", "2001:db8::1"),
        ] {
            assert_eq!(check(host).unwrap(), expected);
        }
    }

    #[test]
    fn addresses_lead_to_their_provider() {
        for (email, provider) in [
            ("a@gmail.com", OAuthProvider::Gmail),
            ("a@GoogleMail.com", OAuthProvider::Gmail),
            ("a@outlook.com", OAuthProvider::Outlook),
            ("a@hotmail.co.uk", OAuthProvider::Outlook),
            ("a@example.onmicrosoft.com", OAuthProvider::Outlook),
        ] {
            assert_eq!(suggest(email).unwrap(), Suggestion::OAuth(provider));
        }
        for (email, is_known, imap_host, smtp_host) in [
            ("a@gmx.de", true, "imap.gmx.net", "smtp.gmx.net"),
            ("a@GMX.com", true, "imap.gmx.com", "mail.gmx.com"),
            ("a@me.com", true, "imap.mail.me.com", "smtp.mail.me.com"),
            (
                "a@notgmail.com",
                false,
                "imap.notgmail.com",
                "smtp.notgmail.com",
            ),
            (
                "a@münchen.example",
                false,
                "imap.xn--mnchen-3ya.example",
                "smtp.xn--mnchen-3ya.example",
            ),
        ] {
            let Suggestion::Password { known, imap, smtp } = suggest(email).unwrap() else {
                panic!("{email} needs no OAuth");
            };
            assert_eq!(
                (known, &*imap.host, &*smtp.host),
                (is_known, imap_host, smtp_host)
            );
        }
        for email in ["a", "a@b@", "a@192.0.2.1", "a@b/c"] {
            assert!(
                matches!(suggest(email), Err(Error::InvalidAddress)),
                "{email}"
            );
        }
    }

    /// Otherwise the interface would suggest something that the engine then refuses.
    #[test]
    fn suggested_servers_can_be_used_with_a_password() {
        for (domains, ..) in PASSWORD_ADDRESSES {
            for domain in *domains {
                let Suggestion::Password { imap, smtp, .. } =
                    suggest(&format!("a@{domain}")).unwrap()
                else {
                    panic!("{domain} needs no OAuth");
                };
                let is_gmx = domain.starts_with("gmx.");
                assert_eq!(provider_of(&imap.host) == Provider::Gmx, is_gmx);
                check_password_server(imap).unwrap();
                check_password_server(smtp).unwrap();
            }
        }
    }

    #[test]
    fn invalid_names_are_refused() {
        for host in ["", " ", ".", "a b", "user@host", "host:993", "imaps://host"] {
            assert!(matches!(check(host), Err(Error::InvalidServer)), "{host}");
        }
    }
}
