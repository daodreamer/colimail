//! Known servers, and which of them refuse passwords (D-12).

use mail_store::accounts::{Provider, Server, TlsMode};
use url::Host;

use crate::{Error, Result};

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
    fn invalid_names_are_refused() {
        for host in ["", " ", ".", "a b", "user@host", "host:993", "imaps://host"] {
            assert!(matches!(check(host), Err(Error::InvalidServer)), "{host}");
        }
    }
}
