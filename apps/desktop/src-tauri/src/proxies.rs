//! Which proxies the system wants for pictures (DESIGN.md section 7, D-117). Each system is asked in
//! its own way, and `mail-engine` knows what the answers mean.

use std::sync::Arc;

use mail_engine::proxies::SystemProxies;

pub fn of_system() -> Arc<dyn SystemProxies> {
    Arc::new(system::proxies())
}

#[cfg(windows)]
mod system {
    use std::time::Duration;

    use colimail_webview2::proxy;
    use mail_engine::proxies::{
        Manual,
        pac::{Detected, ScriptSystem, ScriptedProxies, Settings},
    };

    pub struct Windows;

    pub fn proxies() -> ScriptedProxies<Windows> {
        ScriptedProxies::new(Windows)
    }

    impl ScriptSystem for Windows {
        fn settings(&self) -> Option<Settings> {
            let settings = proxy::settings()?;
            Some(Settings {
                detects: settings.detects,
                script: settings.script,
                manual: Manual {
                    servers: settings.servers.unwrap_or_default(),
                    exceptions: settings.exceptions.unwrap_or_default(),
                },
            })
        }

        fn detect(&self) -> Detected {
            match proxy::detect() {
                Ok(Some(script)) => Detected::Script(script),
                Ok(None) => Detected::Nothing,
                Err(_) => Detected::Failed,
            }
        }

        fn run(&self, script: &str, address: &str, patience: Duration) -> Option<String> {
            proxy::run(script, address, patience)
        }
    }

    #[cfg(test)]
    mod tests {
        use mail_engine::proxies::{Route, SystemProxies};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        use super::*;

        /// The settings are made up, and everything else is what Windows does.
        struct Made(Settings);

        impl ScriptSystem for Made {
            fn settings(&self) -> Option<Settings> {
                Some(self.0.clone())
            }

            fn detect(&self) -> Detected {
                Detected::Nothing
            }

            fn run(&self, script: &str, address: &str, patience: Duration) -> Option<String> {
                proxy::run(script, address, patience)
            }
        }

        async fn publish(script: String) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let _ = stream.read(&mut [0; 1024]).await;
                    let length = script.len();
                    let answer =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{script}");
                    let _ = stream.write_all(answer.as_bytes()).await;
                }
            });
            format!("http://{address}/proxy.pac")
        }

        #[tokio::test]
        async fn windows_runs_scripts_and_hides_nothing() {
            let long = "name.".repeat(40);
            let long_answer = format!("SOCKS5 {long}example:1; DIRECT");
            let long_way = format!("socks5://{long}example:1");
            let returns = |answer: &str| {
                format!("function FindProxyForURL(url, host) {{ return '{answer}'; }}")
            };
            let through = |ways: &str| Route::from_addresses(ways.split(' '));
            for (script, expected) in [
                (returns("DIRECT"), Route::Direct),
                (returns("PROXY a:1; DIRECT"), through("http://a:1")),
                // Windows would only tell the second one, and for the last that there is no proxy.
                (
                    returns("SOCKS5 a:1; PROXY b:2"),
                    through("socks5://a:1 http://b:2"),
                ),
                (returns("SOCKS5 a:1; DIRECT"), through("socks5://a:1")),
                (returns(&long_answer), through(&long_way)),
                (
                    "var FindProxyForURL = function (url, host) {
                       if (isPlainHostName(host) || !dnsDomainIs(host, '.example')) return 'DIRECT';
                       return 'SOCKS4 length' + url.length + ':1';
                     } // the end"
                        .to_owned(),
                    through("socks4://length20:1"),
                ),
                (returns("QUIC a:1; DIRECT"), Route::Unknown),
                (
                    returns("DIRECT").replace("return", "return nothing +"),
                    Route::Unknown,
                ),
                (returns("DIRECT").replace('}', ""), Route::Unknown),
            ] {
                let proxies = ScriptedProxies::new(Made(Settings {
                    detects: true,
                    script: Some(publish(script.clone()).await),
                    manual: Manual::default(),
                }));
                let address = "https://pic.example/".parse().unwrap();
                assert_eq!(proxies.route(address).await, expected, "{script}");
            }
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::time::Duration;

    use mail_engine::proxies::{Route, Routing, SystemProxies, Url};
    use tokio::time::timeout;

    /// Running a script or a command.
    const PATIENCE: Duration = Duration::from_secs(5);

    pub struct System;

    pub fn proxies() -> System {
        System
    }

    impl SystemProxies for System {
        fn route(&self, address: Url) -> Routing<'_> {
            Box::pin(async move {
                let ask = tauri::async_runtime::spawn_blocking(move || ask(&address));
                match timeout(PATIENCE, ask).await {
                    Ok(Ok(Some(route))) => route,
                    _ => Route::Unknown,
                }
            })
        }
    }

    /// GLib knows the settings of the desktop, with what is installed for that. It also runs scripts.
    #[cfg(not(target_os = "macos"))]
    fn ask(address: &Url) -> Option<Route> {
        use gio::prelude::ProxyResolverExt;
        let resolver = gio::ProxyResolver::default();
        let found = resolver
            .lookup(address.as_str(), gio::Cancellable::NONE)
            .ok()?;
        Some(Route::from_addresses(found.iter().map(|way| way.as_str())))
    }

    #[cfg(target_os = "macos")]
    use ask_scutil as ask;

    /// Compiled everywhere, because nobody has a Mac to look after it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn ask_scutil(address: &Url) -> Option<Route> {
        let mut command = std::process::Command::new("/usr/sbin/scutil");
        let output = command.arg("--proxy").output().ok()?;
        let settings = String::from_utf8_lossy(&output.stdout);
        mail_engine::proxies::route_on_macos(&settings, address)
    }

    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        use super::*;

        /// What the settings are is up to the computer, but there is always an answer.
        #[test]
        fn the_desktop_says_which_way_to_go() {
            let address = "https://pic.example/".parse().unwrap();
            assert!(ask(&address).is_some());
            // There is no such command here, so nobody knows.
            assert_eq!(ask_scutil(&address), None);
        }
    }
}
