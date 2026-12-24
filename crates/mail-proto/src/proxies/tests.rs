use super::*;

fn url(text: &str) -> Url {
    text.parse().unwrap()
}

/// As text: `direct`, `unknown` or the proxies.
fn show(route: &Route) -> String {
    match route {
        Route::Direct => "direct".to_owned(),
        Route::Unknown => "unknown".to_owned(),
        Route::Through(servers) => {
            let servers: Vec<_> = servers.iter().map(|server| format!("{server:?}")).collect();
            servers.join(", ")
        }
    }
}

#[test]
fn proxies_of_windows_are_read() {
    for (servers, http, https) in [
        ("", "direct", "direct"),
        (
            "a.example:8080",
            "Http a.example:8080",
            "Http a.example:8080",
        ),
        ("a.example", "Http a.example:80", "Http a.example:80"),
        // The scheme is that of the address, not of the proxy.
        ("http=a:1;https=b:2", "Http a:1", "Http b:2"),
        ("HTTP=a:1 https=https://b:2", "Http a:1", "Https b:2"),
        ("https=b:2", "direct", "Http b:2"),
        ("ftp=c:3", "direct", "direct"),
        ("socks=s:1080", "Socks s:1080", "Socks s:1080"),
        ("socks=s", "Socks s:1080", "Socks s:1080"),
        ("http=a:1;socks=s:2", "Http a:1", "Socks s:2"),
        ("socks=s:2;http=a:1;https=b:3", "Http a:1", "Http b:3"),
        ("socks=socks5://s:2", "Socks5 s:2", "Socks5 s:2"),
        ("socks4://s:2", "Socks4 s:2", "Socks4 s:2"),
        (
            "[2001:db8::1]:3",
            "Http [2001:db8::1]:3",
            "Http [2001:db8::1]:3",
        ),
        // There is a proxy, but nobody can use this.
        ("a.example:port", "unknown", "unknown"),
        ("quic://a:1", "unknown", "unknown"),
        ("http=;https=b:2", "unknown", "Http b:2"),
    ] {
        let manual = Manual {
            servers: servers.to_owned(),
            exceptions: String::new(),
        };
        let route = |address| show(&manual.route(&url(address)));
        assert_eq!(route("http://pic.example/"), http, "{servers}");
        assert_eq!(route("https://pic.example/"), https, "{servers}");
    }
}

#[test]
fn exceptions_of_windows_are_read() {
    let is_direct = |exceptions: &str, address: &str| {
        let manual = Manual {
            servers: "a:1".to_owned(),
            exceptions: exceptions.to_owned(),
        };
        manual.route(&url(address)) == Route::Direct
    };
    for (exceptions, address) in [
        ("pic.example", "https://pic.example/"),
        ("x.example; PIC.example", "https://pic.example/"),
        ("*.example", "https://pic.example/"),
        (".example", "https://pic.example/"),
        ("*", "https://pic.example/"),
        ("p*.ex*le", "https://pic.example/"),
        ("192.168.*", "http://192.168.3.4/"),
        ("https://pic.example", "https://pic.example/"),
        ("pic.example:443", "https://pic.example/"),
        ("[2001:db8::1]", "http://[2001:db8::1]/"),
        ("<local>", "http://router/"),
    ] {
        assert!(is_direct(exceptions, address), "{exceptions} {address}");
    }
    for (exceptions, address) in [
        ("", "https://pic.example/"),
        ("<local>", "https://pic.example/"),
        ("<-loopback>", "https://pic.example/"),
        ("example", "https://pic.example/"),
        ("*.pic.example", "https://pic.example/"),
        ("pic.example", "https://pic.example.com/"),
        ("pic.*.example", "https://pic.example/"),
        ("http://pic.example", "https://pic.example/"),
        ("pic.example:80", "https://pic.example/"),
        ("aba*aba", "https://aba/"),
    ] {
        assert!(!is_direct(exceptions, address), "{exceptions} {address}");
    }
}

#[test]
fn a_way_without_a_proxy_only_counts_first() {
    for (addresses, expected) in [
        (&["direct://"][..], "direct"),
        (&["direct://", "http://a:1"], "direct"),
        (&["http://a:1", "direct://"], "Http a:1"),
        (
            &["socks5://a:1", "socks4a://a:1", "http://b"],
            "Socks5 a:1, Socks4 a:1, Http b:80",
        ),
        (&[], "unknown"),
        (&["quic://a:1", "direct://"], "unknown"),
        (&["quic://a:1", "http://b:2"], "Http b:2"),
    ] {
        let route = Route::from_addresses(addresses.iter().copied());
        assert_eq!(show(&route), expected, "{addresses:?}");
    }
}

#[test]
fn passwords_are_not_shown() {
    let route = Route::from_addresses(["http://me:hunter2@a:1"]);
    assert_eq!(show(&route), "Http a:1");
    assert!(!format!("{route:?}").contains("hunter2"));
}

#[test]
fn variables_come_before_the_system() {
    let route = |http: &str, https: &str, all: &str, no: &str, address: &str| {
        let variables = Variables {
            http: http.to_owned(),
            https: https.to_owned(),
            all: all.to_owned(),
            no: no.to_owned(),
        };
        variables.route(&url(address)).as_ref().map(show)
    };
    let (http, https) = ("http://pic.example/", "https://pic.example/");
    assert_eq!(route("", "", "", "*", http), None);
    assert_eq!(route("a:1", "", "", "", http).unwrap(), "Http a:1");
    assert_eq!(route("a:1", "", "", "", https), None);
    let all = "socks5://b:2";
    assert_eq!(route("a:1", "", all, "", https).unwrap(), "Socks5 b:2");
    assert_eq!(route("a:1", "", all, "example", http).unwrap(), "direct");
    assert_eq!(route("a:1", "", all, "ample", http).unwrap(), "Http a:1");
    assert_eq!(route("", "", "quic://a", "", http).unwrap(), "unknown");
}

#[tokio::test]
async fn a_script_only_gets_to_know_the_server() {
    struct Check;
    impl SystemProxies for Check {
        fn route(&self, address: Url) -> Routing<'_> {
            assert_eq!(address.as_str(), "https://pic.example:444/");
            Box::pin(async { Route::Direct })
        }
    }
    let proxies = Proxies::without_variables(Arc::new(Check));
    let address = url("https://me:pw@pic.example:444/a/b.png?id=recipient#c");
    assert_eq!(proxies.route(&address).await, Route::Direct);
}

/// Written after the documentation and examples of `scutil`: nobody has run this on a Mac.
#[test]
fn settings_of_macos_are_read() {
    let route = |settings: &str, address: &str| {
        let text = format!("<dictionary> {{\n{settings}\n}}\n");
        show(&route_on_macos(&text, &url(address)).unwrap())
    };
    let (http, https) = ("http://pic.example/", "https://pic.example/");
    let all = "  ExceptionsList : <array> {
    0 : *.local
    1 : 169.254/16
    2 : *.intern.example
  }
  FTPPassive : 1
  HTTPEnable : 1
  HTTPPort : 8080
  HTTPProxy : a.example
  HTTPSEnable : 0
  HTTPSPort : 8443
  HTTPSProxy : b.example
  SOCKSEnable : 1
  SOCKSPort : 1080
  SOCKSProxy : ::1
  ProxyAutoDiscoveryEnable : 1
  __SCOPED__ : <dictionary> {
    en0 : <dictionary> {
      ProxyAutoConfigEnable : 1
    }
  }";
    assert_eq!(route(all, http), "Http a.example:8080");
    assert_eq!(route(all, https), "Socks5 [::1]:1080");
    assert_eq!(route(all, "https://a.intern.example/"), "direct");
    assert_eq!(route("  FTPPassive : 1", https), "direct");
    let simple = "HTTPEnable : 1\nHTTPProxy : a\nExcludeSimpleHostnames : 1";
    assert_eq!(route(simple, "http://nas/"), "direct");
    assert_eq!(route(simple, http), "Http a:80");
    assert_eq!(route("HTTPEnable : 1", http), "unknown");
    let script = "ProxyAutoConfigEnable : 1\nProxyAutoConfigURLString : http://a/p.pac";
    assert_eq!(route(script, http), "unknown");
    assert_eq!(route_on_macos("No such command", &url(http)), None);
}
