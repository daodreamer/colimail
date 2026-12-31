//! Whether a message is from whom it says.

use mail_parser::{Message, MessageParser};

use crate::headers::{Address, parse_headers};

/// Where a server writes down what it found out about the sender (RFC 8601).
const RESULTS: &str = "Authentication-Results";

/// Why somebody else may have written a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// The server that received it could not confirm the sender.
    Unconfirmed,
    /// The name of the sender is an address of another domain than the real one.
    Disguised,
}

/// What a message says about its sender.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    /// In lower case. `None` if there is not exactly one.
    pub address: Option<String>,
    pub doubt: Option<Doubt>,
}

/// Reads the headers of a message. Missing results are no reason for doubt, because many servers do
/// not write any.
pub fn sender(raw: &[u8]) -> Sender {
    let from = parse_headers(raw).from;
    let doubt = if is_refuted(&results(raw)) {
        Some(Doubt::Unconfirmed)
    } else if from.iter().any(is_disguised) {
        Some(Doubt::Disguised)
    } else {
        None
    };
    Sender {
        address: match &*from {
            [only] => Some(only.email.to_lowercase()),
            _ => None,
        },
        doubt,
    }
}

/// The results of the server that received the message last, as `method` and `result` in lower
/// case. Servers put their headers at the top, so everything below the first one can be invented by
/// the sender.
fn results(raw: &[u8]) -> Vec<(String, String)> {
    let Some(message) = MessageParser::default().parse(raw) else {
        return Vec::new();
    };
    let headers = message.headers();
    let mut server = None;
    let mut all = Vec::new();
    for header in headers.all(RESULTS) {
        let text = without_comments(&String::from_utf8_lossy(header.raw_value()));
        let (name, results) = split_results(&text);
        match &server {
            None => server = Some(name),
            // Some write a header for each method. Without a name, nobody can tell.
            Some(first) if first.is_some() && *first == name => {}
            Some(_) => break,
        }
        all.extend(results);
    }
    all
}

/// Takes the value of a header apart: the name of the server, which Outlook leaves out, and the
/// results.
fn split_results(text: &str) -> (Option<String>, Vec<(String, String)>) {
    let mut name = None;
    let mut results = Vec::new();
    for (index, part) in text.split(';').enumerate() {
        // There can be spaces around the first `=`, and a version after the method.
        if let Some((method, rest)) = part.split_once('=')
            && let mut words = method.split_whitespace()
            && let (Some(method), None) = (words.next(), words.next())
        {
            let method = method.split('/').next().unwrap_or(method);
            let result = rest.split_whitespace().next().unwrap_or_default();
            results.push((method.to_ascii_lowercase(), result.to_ascii_lowercase()));
        } else if index == 0 {
            name = part.split_whitespace().next().map(str::to_ascii_lowercase);
        }
    }
    (name, results)
}

/// A DKIM signature that is valid according to the server that received the message, as far as it
/// says which one that is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Passed {
    pub domain: Option<String>,
    /// In whose name it was signed: an address, or only `@` and a domain.
    pub identity: Option<String>,
    pub selector: Option<String>,
    /// The first characters of the signature itself.
    pub start: Option<String>,
}

/// Only reads the first header with results, even if the next one seems to be from the same server.
/// Unlike a reason for doubt, a valid signature is something that a sender would like to invent.
pub(crate) fn passed_signatures(message: &Message<'_>) -> Vec<Passed> {
    let headers = message.headers();
    let Some(header) = headers.all(RESULTS).next() else {
        return Vec::new();
    };
    let text = without_comments(&String::from_utf8_lossy(header.raw_value()));
    let passed = |part: &str| {
        let (method, rest) = part.split_once('=')?;
        let method = method.trim().split('/').next()?;
        let mut words = rest.split_whitespace();
        let is_passed =
            method.eq_ignore_ascii_case("dkim") && words.next()?.eq_ignore_ascii_case("pass");
        if !is_passed {
            return None;
        }
        let mut passed = Passed::default();
        for (name, value) in words.filter_map(|word| word.split_once('=')) {
            let place = match name.to_ascii_lowercase().as_str() {
                "header.d" => &mut passed.domain,
                "header.i" => &mut passed.identity,
                "header.s" => &mut passed.selector,
                "header.b" => &mut passed.start,
                _ => continue,
            };
            if !value.is_empty() {
                *place = Some(value.to_owned());
            }
        }
        Some(passed)
    };
    text.split(';').filter_map(passed).collect()
}

/// Comments are in parentheses, which can be nested. Quoted text can contain anything, and nothing
/// in it matters here.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0_usize;
    let mut is_quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if is_quoted || depth > 0 => drop(chars.next()),
            '"' if depth == 0 => is_quoted = !is_quoted,
            _ if is_quoted => {}
            '(' => depth += 1,
            ')' if depth > 0 => {
                depth -= 1;
                out.push(' ');
            }
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// DMARC decides if there is a result, because it is about the visible address. Otherwise SPF must
/// have failed, without a valid DKIM signature.
fn is_refuted(results: &[(String, String)]) -> bool {
    let of = |method: &'static str| {
        let found = results.iter().filter(move |(name, _)| name == method);
        found.map(|(_, result)| &**result)
    };
    match of("dmarc").next() {
        Some("fail") => true,
        Some("pass" | "bestguesspass") => false,
        _ => {
            matches!(of("spf").next(), Some("fail" | "hardfail"))
                && !of("dkim").any(|result| result == "pass")
        }
    }
}

/// Companies write one of their addresses into the name and send from another, so only the domain
/// counts.
fn is_disguised(address: &Address) -> bool {
    let Some(name) = &address.name else {
        return false;
    };
    let real = address.email.to_lowercase();
    let real = real.rsplit_once('@').map_or("", |(_, domain)| domain);
    let name = name.to_lowercase();
    let is_edge = |c: char| c.is_whitespace() || "<>()[]\"'`,;:|“”‘’（）《》【】，；：".contains(c);
    let mut shown = name
        .split(is_edge)
        .map(|word| word.trim_matches('.'))
        .filter_map(|word| {
            let (user, domain) = word.split_once('@')?;
            let is_address = !user.is_empty() && domain.contains('.') && !domain.contains('@');
            is_address.then_some(domain)
        })
        .peekable();
    shown.peek().is_some() && shown.all(|shown| shown != real)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doubt(headers: &str) -> Option<Doubt> {
        sender(format!("{headers}\r\n\r\nText").as_bytes()).doubt
    }

    /// With one line for each header of the server.
    fn found(results: &[&str]) -> Option<Doubt> {
        let lines = results
            .iter()
            .map(|it| format!("Authentication-Results: {it}\r\n"));
        doubt(&format!(
            "{}From: A <a@x.example>",
            lines.collect::<String>()
        ))
    }

    #[test]
    fn dmarc_decides_if_there_is_a_result() {
        let gmail = |dmarc: &str| {
            format!(
                "mx.google.com;\r\n       dkim=pass header.i=@y.example header.s=s header.b=AbC;\r\n       \
                 spf=fail (google.com: domain of a@x.example does not designate 192.0.2.1 as \
                 permitted sender) smtp.mailfrom=a@x.example;\r\n       \
                 dmarc={dmarc} (p=NONE sp=NONE dis=NONE) header.from=x.example"
            )
        };
        assert_eq!(found(&[&gmail("fail")]), Some(Doubt::Unconfirmed));
        assert_eq!(found(&[&gmail("pass")]), None);
        // Outlook does not say who it is.
        let outlook = |dmarc: &str| {
            format!(
                "spf=pass (sender IP is 192.0.2.1)\r\n smtp.mailfrom=y.example; dkim=none (message \
                 not signed)\r\n header.d=none;dmarc={dmarc} action=none header.from=x.example;"
            )
        };
        assert_eq!(found(&[&outlook("fail")]), Some(Doubt::Unconfirmed));
        assert_eq!(found(&[&outlook("bestguesspass")]), None);
    }

    #[test]
    fn without_dmarc_both_others_have_to_fail() {
        for (results, expected) in [
            ("mx.example; spf=fail", true),
            (
                "mx.example 1; SPF = Fail smtp.mailfrom=x.example; dkim/1=fail",
                true,
            ),
            ("mx.example; spf=fail; dmarc=none", true),
            ("mx.example; spf=fail; dkim=fail; dkim=pass", false),
            ("mx.example; spf=softfail; dkim=none", false),
            ("mx.example; dkim=fail", false),
            ("mx.example; none", false),
            ("mx.example; spf=pass (dmarc=fail; (x) spf=fail) a=b", false),
            ("mx.example; spf=pass reason=\"a; dmarc=fail\"", false),
            ("", false),
        ] {
            let expected = expected.then_some(Doubt::Unconfirmed);
            assert_eq!(found(&[results]), expected, "{results}");
        }
        assert_eq!(doubt("From: A <a@x.example>"), None);
    }

    #[test]
    fn only_the_last_server_is_believed() {
        // Each method has its own header there.
        let own = ["mx.example; dkim=pass", "mx.example; spf=fail"];
        assert_eq!(found(&own), None);
        let own = ["mx.example; dkim=none", "MX.example; dmarc=fail"];
        assert_eq!(found(&own), Some(Doubt::Unconfirmed));
        // The sender can write some as well, but they are below.
        let forged = ["mx.example; dmarc=fail", "other.example; dmarc=pass"];
        assert_eq!(found(&forged), Some(Doubt::Unconfirmed));
        let older = ["mx.example; dmarc=pass", "relay.example; dmarc=fail"];
        assert_eq!(found(&older), None);
        assert_eq!(found(&["spf=pass", "dmarc=fail"]), None);
    }

    #[test]
    fn a_name_must_not_be_another_address() {
        for (from, expected) in [
            ("\"service@bank.example\" <x@evil.example>", true),
            ("\"Bank (Service@Bank.example)\" <x@evil.example>", true),
            (
                "=?UTF-8?B?6ZO26KGM77yac2VydmljZUBiYW5rLmV4YW1wbGU=?= <x@evil.example>",
                true,
            ),
            ("\"X@evil.example\" <x@Evil.example>", false),
            ("\"news@shop.example\" <noreply@Shop.example>", false),
            ("\"news@shop.example\" <x@shop.example.evil.example>", true),
            ("\"news@shop.example\" <x@notshop.example>", true),
            ("\"me @ work\" <x@evil.example>", false),
            ("\"@handle\" <x@evil.example>", false),
            ("Bank <x@evil.example>", false),
            ("x@evil.example", false),
        ] {
            let expected = expected.then_some(Doubt::Disguised);
            assert_eq!(doubt(&format!("From: {from}")), expected, "{from}");
        }
    }

    #[test]
    fn only_one_sender_has_an_address() {
        let address = |from: &str| sender(format!("{from}\r\n\r\n").as_bytes()).address;
        assert_eq!(
            address("From: A <A@X.example>").as_deref(),
            Some("a@x.example")
        );
        assert_eq!(address("From: a@x.example, b@x.example"), None);
        assert_eq!(address("From: a@x.example\r\nFrom: b@x.example"), None);
        assert_eq!(address("Subject: x"), None);
    }
}
