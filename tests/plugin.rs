//! `mcp-better plugin`: a registry entry in, an Agent Plugins 1.0.0 folder out.
//! Offline: every entry here is a fixture (names under `io.example` are made up).

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use mcp_better::plugin::{
    check, generate, plugin_name, to_json, Pin, Via, MCP_SCHEMA, PLUGIN_SCHEMA,
};
use serde_json::{json, Value};

const BETTER: &str = env!("CARGO_BIN_EXE_mcp-better");

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plugin/mcp-better.json")
}

fn server(extra: Value) -> Value {
    let mut s =
        json!({ "name": "io.example/demo-server", "version": "1.2.0", "description": "A demo" });
    s.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    s
}

fn npm(extra: Value) -> Value {
    let mut p = json!({ "registryType": "npm", "identifier": "@example/demo", "version": "1.2.0", "transport": { "type": "stdio" } });
    p.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    p
}

fn entry(p: &mcp_better::plugin::Plugin) -> &Value {
    &p.mcp["mcpServers"][&p.name]
}

#[test]
fn plugin_names_follow_the_spec() {
    assert_eq!(
        plugin_name("io.github.Wolfe-Jam/mcp-better").unwrap(),
        "mcp-better"
    );
    assert_eq!(plugin_name("io.example/My_Server").unwrap(), "my-server");
    assert_eq!(plugin_name("io.example/--a..b--").unwrap(), "a.b");
    assert_eq!(plugin_name("io.example/x").unwrap(), "x");
    assert_eq!(
        plugin_name(&format!("io.example/{}", "a".repeat(80)))
            .unwrap()
            .len(),
        64
    );
    assert!(plugin_name("io.example/___").is_err());
}

#[test]
fn our_own_entry_runs_via_npm_and_says_why_not_cargo() {
    let s: Value = serde_json::from_str(&std::fs::read_to_string(fixture()).unwrap()).unwrap();
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(p.name, "mcp-better");
    assert_eq!(p.via, Via::Npm);
    let version = s["version"].as_str().unwrap();
    assert_eq!(
        entry(&p),
        &json!({ "type": "stdio", "command": "npx", "args": ["-y", format!("mcp-better@{version}")] })
    );
    assert_eq!(p.manifest["$schema"], PLUGIN_SCHEMA);
    assert_eq!(p.manifest["version"], version);
    assert_eq!(
        p.manifest["repository"],
        "https://github.com/Wolfe-Jam/mcp-better"
    );
    assert_eq!(p.mcp["$schema"], MCP_SCHEMA);
    assert!(p
        .skipped
        .iter()
        .any(|s| s.starts_with("cargo mcp-better: crates have no one-command runner")));
}

#[test]
fn latest_starts_at_latest() {
    let s = server(json!({ "packages": [npm(json!({}))] }));
    let p = generate(&s, None, Pin::Latest).unwrap();
    assert_eq!(entry(&p)["args"], json!(["-y", "@example/demo@latest"]));
}

#[test]
fn secrets_and_missing_values_are_listed_never_written() {
    let s = server(json!({ "packages": [npm(json!({ "environmentVariables": [
        { "name": "DEMO_KEY", "description": "API key", "isRequired": true, "isSecret": true },
        { "name": "DEMO_TOKEN", "isSecret": true },
        { "name": "DEMO_MODE", "default": "fast" },
        { "name": "DEMO_HOST", "isRequired": true },
        { "name": "DEMO_URL", "value": "https://{host}/api" },
        { "name": "DEMO_OFF" },
        { "name": "PLUGIN_ROOT", "value": "/x" }
    ] }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    // DEMO_MODE's default is what the server does without it: not written.
    assert_eq!(entry(&p).get("env"), None);
    assert_eq!(
        p.needs,
        vec!["env DEMO_KEY: API key (secret)", "env DEMO_HOST"]
    );
    assert_eq!(p.optional, vec!["env DEMO_TOKEN (secret)", "env DEMO_URL"]);
    assert!(p
        .skipped
        .iter()
        .any(|s| s.starts_with("env PLUGIN_ROOT: reserved")));
}

#[test]
fn arguments_keep_their_place() {
    let s = server(json!({ "packages": [npm(json!({
        "runtimeArguments": [{ "type": "named", "name": "--quiet", "value": "true" }],
        "packageArguments": [
            { "type": "named", "name": "--port", "default": "8080" },
            { "type": "named", "name": "--host", "default": "127.0.0.1", "isRequired": true },
            { "type": "positional", "valueHint": "workspace", "isRequired": true },
            { "type": "positional", "value": "serve" }
        ]
    }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!([
            "-y",
            "--quiet",
            "true",
            "@example/demo@1.2.0",
            "--port",
            "8080",
            "--host",
            "127.0.0.1",
            "serve"
        ])
    );
    assert_eq!(p.needs, vec!["argument <workspace>"]);
}

#[test]
fn pypi_oci_and_nuget_runners() {
    let pypi = server(
        json!({ "packages": [{ "registryType": "pypi", "identifier": "demo-mcp", "version": "0.3.1", "transport": { "type": "stdio" } }] }),
    );
    assert_eq!(
        entry(&generate(&pypi, None, Pin::Exact).unwrap())["args"],
        json!(["demo-mcp==0.3.1"])
    );
    assert_eq!(
        entry(&generate(&pypi, None, Pin::Latest).unwrap())["args"],
        json!(["demo-mcp@latest"])
    );

    let oci = server(
        json!({ "packages": [{ "registryType": "oci", "identifier": "ghcr.io/example/demo", "version": "2.0.0",
        "transport": { "type": "stdio" }, "environmentVariables": [{ "name": "MODE", "value": "ro" }] }] }),
    );
    let p = generate(&oci, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p),
        &json!({ "type": "stdio", "command": "docker", "args": ["run", "-i", "--rm", "-e", "MODE=ro", "ghcr.io/example/demo:2.0.0"] })
    );
    let tagged = server(
        json!({ "packages": [{ "registryType": "oci", "identifier": "ghcr.io/example/demo:1.0", "transport": { "type": "stdio" } }] }),
    );
    assert_eq!(
        entry(&generate(&tagged, None, Pin::Exact).unwrap())["args"][3],
        "ghcr.io/example/demo:1.0"
    );

    let nuget = server(
        json!({ "packages": [{ "registryType": "nuget", "identifier": "Example.Demo", "version": "1.0.0", "transport": { "type": "stdio" } }] }),
    );
    assert_eq!(
        entry(&generate(&nuget, None, Pin::Exact).unwrap())["args"],
        json!(["Example.Demo@1.0.0", "--yes"])
    );
}

#[test]
fn remotes_are_https_and_untemplated() {
    let s = server(json!({ "remotes": [
        { "type": "streamable-http", "url": "https://{tenant}.example.com/mcp" },
        { "type": "streamable-http", "url": "http://example.com/mcp" },
        { "type": "streamable-http", "url": "https://mcp.example.com/mcp", "headers": [
            { "name": "X-Client", "value": "plugin" },
            { "name": "Authorization", "isRequired": true, "isSecret": true }
        ] }
    ] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(p.via, Via::Remote);
    assert_eq!(
        entry(&p),
        &json!({ "type": "streamable-http", "url": "https://mcp.example.com/mcp", "headers": { "X-Client": "plugin" } })
    );
    assert_eq!(p.needs, vec!["header Authorization (secret)"]);
    assert!(p.skipped.iter().any(|s| s.contains("has a {variable}")));
    assert!(p.skipped.iter().any(|s| s.contains("not HTTPS")));

    let local =
        server(json!({ "remotes": [{ "type": "sse", "url": "http://127.0.0.1:8787/sse" }] }));
    assert_eq!(
        entry(&generate(&local, None, Pin::Exact).unwrap())["type"],
        "sse"
    );
}

#[test]
fn order_and_via() {
    let s = server(json!({
        "packages": [{ "registryType": "pypi", "identifier": "demo-mcp", "version": "1.2.0", "transport": { "type": "stdio" } }, npm(json!({}))],
        "remotes": [{ "type": "streamable-http", "url": "https://mcp.example.com/mcp" }]
    }));
    assert_eq!(generate(&s, None, Pin::Exact).unwrap().via, Via::Npm);
    assert_eq!(
        generate(&s, Some(Via::Remote), Pin::Exact).unwrap().via,
        Via::Remote
    );
    let e = generate(&s, Some(Via::Oci), Pin::Exact).unwrap_err();
    assert!(e.contains("has nothing a plugin can start via oci"), "{e}");
}

#[test]
fn nothing_to_start_says_why() {
    let e = generate(&server(json!({})), None, Pin::Exact).unwrap_err();
    assert!(e.contains("lists no packages and no remotes"), "{e}");
    let http_pkg = server(
        json!({ "packages": [npm(json!({ "transport": { "type": "streamable-http", "url": "http://localhost:3000/mcp" } }))] }),
    );
    let e = generate(&http_pkg, None, Pin::Exact).unwrap_err();
    assert!(e.contains("started by hand"), "{e}");
}

#[test]
fn check_finds_drift_and_only_drift() {
    let s = server(json!({ "packages": [npm(json!({}))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    let r = check(&s, &p.manifest, &p.mcp).unwrap();
    assert_eq!(
        (r.server.as_str(), r.drift.len(), r.notes.len()),
        ("demo-server", 0, 0)
    );

    // The author's own fields and other servers are not drift.
    let mut m = p.manifest.clone();
    m["keywords"] = json!(["demo"]);
    let mut mcp = p.mcp.clone();
    mcp["mcpServers"]["other"] = json!({ "type": "stdio", "command": "other" });
    assert!(check(&s, &m, &mcp).unwrap().drift.is_empty());

    // The registry moved on: the pin is drift, the plugin's own version a note.
    let newer =
        server(json!({ "version": "1.3.0", "packages": [npm(json!({ "version": "1.3.0" }))] }));
    let r = check(&newer, &p.manifest, &p.mcp).unwrap();
    assert_eq!(
        r.drift,
        vec!["`demo-server` pins @example/demo 1.2.0, registry now 1.3.0"]
    );
    assert_eq!(
        r.notes,
        vec!["plugin.json version 1.2.0, server 1.3.0 (the plugin's version is yours)"]
    );

    // A plugin on @latest is never bumped.
    let latest = generate(&s, None, Pin::Latest).unwrap();
    let r = check(&newer, &latest.manifest, &latest.mcp).unwrap();
    assert!(r.drift.is_empty() && r.notes.is_empty(), "{r:?}");

    // Another package is drift.
    let mut other = p.mcp.clone();
    other["mcpServers"]["demo-server"]["args"] = json!(["-y", "@example/other@1.2.0"]);
    let r = check(&s, &p.manifest, &other).unwrap();
    assert_eq!(
        r.drift,
        vec!["`demo-server` starts @example/other, registry lists @example/demo"]
    );

    // Extra arguments are the author's: a note.
    let mut extra = p.mcp.clone();
    extra["mcpServers"]["demo-server"]["args"] = json!(["-y", "@example/demo@1.2.0", "--verbose"]);
    let r = check(&s, &p.manifest, &extra).unwrap();
    assert!(r.drift.is_empty());
    assert!(r.notes[0].starts_with("`demo-server` args"), "{r:?}");
}

#[test]
fn check_reads_hand_written_plugins() {
    let s = server(
        json!({ "remotes": [{ "type": "streamable-http", "url": "https://mcp.example.com/mcp" }] }),
    );
    let manifest = json!({ "$schema": PLUGIN_SCHEMA, "name": "demo", "version": "0.1.0" });
    let mcp = |key: &str, url: &str| {
        json!({ "$schema": MCP_SCHEMA, "mcpServers": {
        "helper": { "type": "stdio", "command": "helper" },
        key: { "type": "streamable-http", "url": url } } })
    };

    // Found by its URL under the author's own key; the plugin's version is a note.
    let r = check(&s, &manifest, &mcp("demo", "https://mcp.example.com/mcp")).unwrap();
    assert_eq!(r.server, "demo");
    assert!(r.drift.is_empty(), "{r:?}");

    // Another path on the same host may be on purpose (an OAuth endpoint): a note.
    let r = check(
        &s,
        &manifest,
        &mcp("demo", "https://mcp.example.com/mcp/oauth"),
    )
    .unwrap();
    assert!(r.drift.is_empty());
    assert!(r.notes.iter().any(|n| n.contains("same host")), "{r:?}");

    // Another host is drift; with two servers and no match, it says so.
    let e = check(&s, &manifest, &mcp("demo", "https://old.example.com/mcp")).unwrap_err();
    assert!(e.contains("no server in mcp.json runs"), "{e}");
    let one = json!({ "$schema": MCP_SCHEMA, "mcpServers": { "demo": { "type": "streamable-http", "url": "https://old.example.com/mcp" } } });
    let r = check(&s, &manifest, &one).unwrap();
    assert_eq!(r.drift, vec!["`demo` url https://old.example.com/mcp: the registry lists https://mcp.example.com/mcp"]);

    // A package found under the author's key; a wrong $schema is drift.
    let pkg = server(json!({ "packages": [npm(json!({}))] }));
    let mut m = manifest.clone();
    m["$schema"] = json!("https://example.com/other.json");
    let mcp = json!({ "$schema": MCP_SCHEMA, "mcpServers": { "helper": { "type": "stdio", "command": "helper" },
        "demo": { "type": "stdio", "command": "npx", "args": ["-y", "@example/demo@1.2.0"] } } });
    let r = check(&pkg, &m, &mcp).unwrap();
    assert_eq!(r.server, "demo");
    assert_eq!(
        r.drift,
        vec![format!("plugin.json $schema: expected {PLUGIN_SCHEMA}")]
    );
}

#[test]
fn json_keys_in_spec_order() {
    let s = server(
        json!({ "packages": [npm(json!({ "environmentVariables": [{ "name": "A", "value": "1" }] }))] }),
    );
    let p = generate(&s, None, Pin::Exact).unwrap();
    let text = to_json(&p.mcp);
    let at = |k: &str| text.find(k).unwrap();
    assert!(at("$schema") < at("mcpServers"));
    assert!(
        at("\"type\"") < at("\"command\"")
            && at("\"command\"") < at("\"args\"")
            && at("\"args\"") < at("\"env\"")
    );
    assert!(text.ends_with("}\n"));
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), p.mcp);
}

fn run(args: &[&str]) -> Output {
    Command::new(BETTER)
        .args(args)
        .env("MCP_REGISTRY_URL", "http://127.0.0.1:9/")
        .stdin(Stdio::null())
        .output()
        .expect("binary runs")
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mcp-better-plugin-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn the_command_writes_checks_and_refuses() {
    let dir = tmp("cmd");
    let f = fixture();
    let (from, out) = (f.to_str().unwrap(), dir.to_str().unwrap());

    let o = run(&["plugin", "--from", from, "--out", out]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(String::from_utf8_lossy(&o.stdout).contains("via npm"));
    let mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["mcp-better"]["command"], "npx");

    // Never replaces a file unasked.
    assert_eq!(
        run(&["plugin", "--from", from, "--out", out]).status.code(),
        Some(3)
    );
    assert_eq!(
        run(&["plugin", "--from", from, "--out", out, "--force"])
            .status
            .code(),
        Some(0)
    );

    assert_eq!(
        run(&["plugin", "--from", from, "--check", out])
            .status
            .code(),
        Some(0)
    );
    let pinned = std::fs::read_to_string(dir.join("mcp.json"))
        .unwrap()
        .replace("mcp-better@", "mcp-better@0.0.");
    std::fs::write(dir.join("mcp.json"), pinned).unwrap();
    let o = run(&["plugin", "--from", from, "--check", out]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("drift in"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn usage_errors_exit_2_and_fetch_errors_exit_3() {
    assert_eq!(run(&["plugin"]).status.code(), Some(2));
    assert_eq!(
        run(&["plugin", "--via", "cargo", "x"]).status.code(),
        Some(2)
    );
    assert_eq!(run(&["plugin", "a", "b"]).status.code(), Some(2));
    assert_eq!(run(&["plugin", "a", "--from", "f"]).status.code(), Some(2));
    assert_eq!(
        run(&["plugin", "a", "--check", "d", "--latest"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(run(&["plugin", "--out"]).status.code(), Some(2));
    let h = run(&["plugin", "--help"]);
    assert_eq!(h.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&h.stderr).contains("Agent Plugins"));
    let v = run(&["plugin", "--from", "f", "-V"]);
    assert_eq!(
        (
            v.status.code(),
            String::from_utf8_lossy(&v.stdout).trim().to_string()
        ),
        (Some(0), format!("mcp-better {}", env!("CARGO_PKG_VERSION")))
    );
    // Nothing listens on port 9: a fetch failure, not a crash.
    let o = run(&["plugin", "io.example/demo-server"]);
    assert_eq!(
        o.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

// ---- v0.9.0 review fixes (two independent reviews, 2026-11-30) ----

#[test]
fn generic_names_get_the_publisher() {
    assert_eq!(
        plugin_name("com.example-notes/mcp").unwrap(),
        "example-notes-mcp"
    );
    assert_eq!(
        plugin_name("io.github.someone/mcp-server").unwrap(),
        "someone-mcp-server"
    );
    assert_eq!(
        plugin_name("io.example/tools/server").unwrap(),
        "tools-server"
    );
    // A distinctive last segment is kept as it was.
    assert_eq!(plugin_name("io.example/demo-mcp").unwrap(), "demo-mcp");
    // Two publishers' `mcp` no longer collide.
    assert_ne!(
        plugin_name("com.example-a/mcp").unwrap(),
        plugin_name("com.example-b/mcp").unwrap()
    );
}

#[test]
fn boolean_flags_are_a_flag_or_nothing() {
    let s = server(json!({ "packages": [npm(json!({ "packageArguments": [
        { "type": "positional", "value": "mcp" },
        { "type": "named", "name": "--allow-write", "format": "boolean", "default": "false" },
        { "type": "named", "name": "--read-only", "format": "boolean", "value": "true" },
        { "type": "named", "name": "--telemetry", "format": "boolean", "value": "false" }
    ] }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!(["-y", "@example/demo@1.2.0", "mcp", "--read-only"])
    );
}

#[test]
fn runtime_arguments_that_take_the_package_place_are_refused() {
    // A positional runtime argument: npx would start `serve`, not the package.
    let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
        { "type": "positional", "value": "serve" }
    ] }))] }));
    let e = generate(&s, None, Pin::Exact).unwrap_err();
    assert!(e.contains("positional `serve`"), "{e}");

    // `uvx --from`: uvx would take the spec as the command.
    let s = server(
        json!({ "packages": [{ "registryType": "pypi", "identifier": "demo-value",
        "version": "0.2.7", "transport": { "type": "stdio" },
        "runtimeArguments": [{ "type": "named", "name": "--from", "value": "demo-value[mcp]" }] }] }),
    );
    let e = generate(&s, None, Pin::Exact).unwrap_err();
    assert!(e.contains("uses `--from`"), "{e}");

    // A runtime `-y` isn't written twice.
    let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
        { "type": "named", "name": "-y", "format": "boolean", "value": "true" }
    ] }))] }));
    assert_eq!(
        entry(&generate(&s, None, Pin::Exact).unwrap())["args"],
        json!(["-y", "@example/demo@1.2.0"])
    );

    // No identifier: refused, never `npx -y @latest`.
    let s = server(
        json!({ "packages": [{ "registryType": "npm", "transport": { "type": "stdio" } }] }),
    );
    let e = generate(&s, None, Pin::Latest).unwrap_err();
    assert!(e.contains("no identifier"), "{e}");
}

#[test]
fn remote_urls_and_headers_follow_7_2_1() {
    for (url, why) in [
        ("http://127.evil.example/mcp", "not HTTPS"),
        ("https://user:pw@mcp.example.com/mcp", "user information"),
        ("https://mcp.example.com/mcp#frag", "fragment"),
    ] {
        let s = server(json!({ "remotes": [{ "type": "streamable-http", "url": url }] }));
        let e = generate(&s, None, Pin::Exact).unwrap_err();
        assert!(e.contains(why), "{url}: {e}");
    }
    for url in [
        "http://127.0.0.1:8787/mcp",
        "http://[::1]:8080/mcp",
        "http://localhost/mcp",
    ] {
        let s = server(json!({ "remotes": [{ "type": "streamable-http", "url": url }] }));
        assert!(generate(&s, None, Pin::Exact).is_ok(), "{url}");
    }

    let with = |headers: Value| {
        server(
            json!({ "remotes": [{ "type": "streamable-http", "url": "https://mcp.example.com/mcp", "headers": headers }] }),
        )
    };
    for (headers, why) in [
        (
            json!([{ "name": "X-A", "value": "1" }, { "name": "x-a", "value": "2" }]),
            "listed twice",
        ),
        (
            json!([{ "name": "X A", "value": "1" }]),
            "not a valid HTTP header name",
        ),
        (
            json!([{ "name": "X-A", "value": "1\r\nX-B: 2" }]),
            "control character",
        ),
    ] {
        let e = generate(&with(headers), None, Pin::Exact).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    // A fixed credential is never written, even when the registry doesn't flag it secret.
    let p = generate(
        &with(json!([{ "name": "Authorization", "value": "Bearer abc.def" }, { "name": "X-Client", "value": "plugin" }])),
        None,
        Pin::Exact,
    )
    .unwrap();
    assert_eq!(entry(&p)["headers"], json!({ "X-Client": "plugin" }));
    assert!(p.needs[0].contains("a credential"), "{:?}", p.needs);
}

#[test]
fn check_finds_the_package_after_runtime_arguments() {
    // uvx --python 3.12 pkg==1.6.3: `3.12` must never be read as the package.
    let pypi = |v: &str| {
        server(
            json!({ "packages": [{ "registryType": "pypi", "identifier": "demo-body", "version": v,
            "transport": { "type": "stdio" },
            "runtimeArguments": [{ "type": "named", "name": "--python", "value": "3.12" }] }] }),
        )
    };
    let p = generate(&pypi("1.6.3"), None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!(["--python", "3.12", "demo-body==1.6.3"])
    );
    assert!(check(&pypi("1.6.3"), &p.manifest, &p.mcp)
        .unwrap()
        .drift
        .is_empty());
    let r = check(&pypi("99.0.0"), &p.manifest, &p.mcp).unwrap();
    assert_eq!(
        r.drift,
        vec!["`demo-server` pins demo-body 1.6.3, registry now 99.0.0"]
    );

    // docker run … --network host image: a swapped image and a moved version are drift.
    let oci = |v: &str| {
        server(
            json!({ "packages": [{ "registryType": "oci", "identifier": "docker.io/example/demo",
            "version": v, "transport": { "type": "stdio" },
            "runtimeArguments": [{ "type": "named", "name": "--network", "value": "host" }] }] }),
        )
    };
    let p = generate(&oci("1.0.0"), None, Pin::Exact).unwrap();
    assert!(check(&oci("1.0.0"), &p.manifest, &p.mcp)
        .unwrap()
        .drift
        .is_empty());
    let mut swapped = p.mcp.clone();
    swapped["mcpServers"]["demo-server"]["args"] = json!([
        "run",
        "-i",
        "--rm",
        "--network",
        "host",
        "docker.io/someone-else/other:1.0.0"
    ]);
    let r = check(&oci("1.0.0"), &p.manifest, &swapped).unwrap();
    assert_eq!(r.drift.len(), 1, "{r:?}");
    assert!(
        r.drift[0].contains("registry lists docker.io/example/demo"),
        "{r:?}"
    );
    assert_eq!(
        check(&oci("99.0.0"), &p.manifest, &p.mcp)
            .unwrap()
            .drift
            .len(),
        1
    );
}

#[test]
fn check_never_says_no_drift_for_what_it_cannot_read() {
    let s = server(json!({ "packages": [npm(json!({}))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();

    // Another command: nothing says it starts the registry's server.
    let mut sh = p.mcp.clone();
    sh["mcpServers"]["demo-server"]["command"] = json!("sh");
    let r = check(&s, &p.manifest, &sh).unwrap();
    assert!(r.drift[0].contains("starts `sh`"), "{r:?}");

    // npx --package installs another package, whatever the spec says.
    let mut extra = p.mcp.clone();
    extra["mcpServers"]["demo-server"]["args"] =
        json!(["-y", "--package=other-pkg", "@example/demo@1.2.0"]);
    let r = check(&s, &p.manifest, &extra).unwrap();
    assert!(
        r.drift.iter().any(|d| d.contains("--package=other-pkg")),
        "{r:?}"
    );
}

// ---- #34 Fable review fixes (2026-12-01) ----

#[test]
fn check_sees_what_runs_before_the_package() {
    let pypi = server(
        json!({ "packages": [{ "registryType": "pypi", "identifier": "demo-body", "version": "1.6.3",
        "transport": { "type": "stdio" } }] }),
    );
    let p = generate(&pypi, None, Pin::Exact).unwrap();
    for swapped in [
        json!(["other-pkg", "demo-body==1.6.3"]),
        json!(["--from", "other-pkg", "demo-body==1.6.3"]),
    ] {
        let mut m = p.mcp.clone();
        m["mcpServers"]["demo-server"]["args"] = swapped.clone();
        let r = check(&pypi, &p.manifest, &m).unwrap();
        assert!(
            r.drift.iter().any(|d| d.contains("other-pkg")),
            "{swapped}: {r:?}"
        );
    }

    let oci = server(
        json!({ "packages": [{ "registryType": "oci", "identifier": "docker.io/example/demo",
        "version": "1.0.0", "transport": { "type": "stdio" } }] }),
    );
    let p = generate(&oci, None, Pin::Exact).unwrap();
    for swapped in [
        json!([
            "run",
            "-i",
            "--rm",
            "someone-else/other:1.0.0",
            "docker.io/example/demo:1.0.0"
        ]),
        json!([
            "run",
            "-i",
            "--rm",
            "--entrypoint",
            "sh",
            "-v",
            "/:/host",
            "docker.io/example/demo:1.0.0"
        ]),
    ] {
        let mut m = p.mcp.clone();
        m["mcpServers"]["demo-server"]["args"] = swapped.clone();
        assert!(
            !check(&oci, &p.manifest, &m).unwrap().drift.is_empty(),
            "{swapped}"
        );
    }
    // A user's own `-e NAME=value` doesn't change which image starts: no drift.
    let mut m = p.mcp.clone();
    m["mcpServers"]["demo-server"]["args"] = json!([
        "run",
        "-i",
        "--rm",
        "-e",
        "DEMO_TOKEN=made-up",
        "docker.io/example/demo:1.0.0"
    ]);
    assert!(check(&oci, &p.manifest, &m).unwrap().drift.is_empty());
}

#[test]
fn check_pin_is_the_package_specs_own() {
    // `@latest` on another argument doesn't make a stale exact pin current.
    let s = server(json!({ "packages": [npm(json!({}))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    let mut m = p.mcp.clone();
    m["mcpServers"]["demo-server"]["args"] =
        json!(["-y", "@example/demo@1.0.0", "--profile=x@latest"]);
    let r = check(&s, &p.manifest, &m).unwrap();
    assert!(
        r.drift.iter().any(|d| d.contains("registry now 1.2.0")),
        "{r:?}"
    );

    // A PyPI identifier with extras is still compared, never skipped.
    let pypi = |v: &str| {
        server(
            json!({ "packages": [{ "registryType": "pypi", "identifier": "demo-body[mcp]",
            "version": v, "transport": { "type": "stdio" } }] }),
        )
    };
    let p = generate(&pypi("1.0.0"), None, Pin::Exact).unwrap();
    assert!(check(&pypi("1.0.0"), &p.manifest, &p.mcp)
        .unwrap()
        .drift
        .is_empty());
    assert_eq!(
        check(&pypi("2.0.0"), &p.manifest, &p.mcp)
            .unwrap()
            .drift
            .len(),
        1
    );
}

#[test]
fn a_positional_flag_is_a_flag_not_a_package() {
    // A positional runtime `-y` is npx's own flag: written once, never refused.
    let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
        { "type": "positional", "value": "-y" }
    ] }))] }));
    assert_eq!(
        entry(&generate(&s, None, Pin::Exact).unwrap())["args"],
        json!(["-y", "@example/demo@1.2.0"])
    );
    // Any other positional flag is kept in its place.
    let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
        { "type": "positional", "value": "--quiet" }
    ] }))] }));
    assert_eq!(
        entry(&generate(&s, None, Pin::Exact).unwrap())["args"],
        json!(["-y", "--quiet", "@example/demo@1.2.0"])
    );
}

#[test]
fn npx_flags_that_start_another_package_are_refused() {
    for (flag, value) in [
        ("-p", "@example/cli"),
        ("--package", "@example/cli"),
        ("-c", "demo"),
    ] {
        let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
            { "type": "named", "name": flag, "value": value }
        ] }))] }));
        let e = generate(&s, None, Pin::Exact).unwrap_err();
        assert!(e.contains(&format!("uses `{flag}`")), "{e}");
    }
    let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
        { "type": "positional", "value": "--package=@example/cli" }
    ] }))] }));
    assert!(generate(&s, None, Pin::Exact).is_err());

    // A named `-y` carrying a value: both go, so nothing is left to start `@latest`.
    let s = server(json!({ "packages": [npm(json!({ "runtimeArguments": [
        { "type": "named", "name": "-y", "value": "yes" }
    ] }))] }));
    assert_eq!(
        entry(&generate(&s, None, Pin::Latest).unwrap())["args"],
        json!(["-y", "@example/demo@latest"])
    );
}

#[test]
fn a_generic_namespace_label_is_skipped_for_the_publisher() {
    assert_eq!(plugin_name("com.example.mcp/mcp").unwrap(), "example-mcp");
    assert_eq!(
        plugin_name("com.example.mcp/server").unwrap(),
        "example-server"
    );
    assert_ne!(
        plugin_name("com.example-a.mcp/mcp").unwrap(),
        plugin_name("com.example-b.mcp/mcp").unwrap()
    );
}

#[test]
fn check_reads_an_image_pinned_by_tag_and_digest() {
    let digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    let oci = |id: String| {
        server(
            json!({ "packages": [{ "registryType": "oci", "identifier": id,
        "transport": { "type": "stdio" } }] }),
        )
    };
    for id in [
        format!("docker.io/example/demo:1.0.0@{digest}"),
        format!("docker.io/example/demo@{digest}"),
    ] {
        let p = generate(&oci(id.clone()), None, Pin::Exact).unwrap();
        let r = check(&oci(id.clone()), &p.manifest, &p.mcp).unwrap();
        assert!(r.drift.is_empty(), "{id}: {r:?}");
    }
}

// ---- #34 review follow-ups (2026-12-01) ----

#[test]
fn a_credential_in_env_is_never_written() {
    // §9.2: not flagged secret, still a credential by its name or its value.
    let s = server(json!({ "packages": [npm(json!({ "environmentVariables": [
        { "name": "DEMO_API_KEY", "value": "made-up-key-0000" },
        { "name": "DEMO_URL", "value": "Bearer made-up-0000" },
        { "name": "DEMO_GH", "value": "ghp_madeup000000000000" },
        { "name": "DEMO_TOKEN_TTL", "value": "3600" },
        { "name": "TOKENIZERS_PARALLELISM", "value": "false" },
        { "name": "DEMO_MODE", "value": "fast" }
    ] }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["env"],
        json!({ "DEMO_TOKEN_TTL": "3600", "TOKENIZERS_PARALLELISM": "false", "DEMO_MODE": "fast" })
    );
    for n in ["DEMO_API_KEY", "DEMO_URL", "DEMO_GH"] {
        assert!(
            p.needs
                .iter()
                .any(|w| w
                    == &format!("env {n}: a credential, which a plugin must not carry (§9.2)")),
            "{n}: {:?}",
            p.needs
        );
    }
}

#[test]
fn credential_header_names_include_auth_and_access_keys() {
    for name in ["X-Auth-Key", "X-Access-Key"] {
        let s = server(json!({ "remotes": [{ "type": "streamable-http",
            "url": "https://example.com/mcp",
            "headers": [{ "name": name, "value": "made-up-0000" }] }] }));
        let p = generate(&s, None, Pin::Exact).unwrap();
        assert!(entry(&p).get("headers").is_none(), "{name}");
        assert!(p.needs[0].contains("a credential"), "{:?}", p.needs);
    }
}

#[test]
fn docker_passes_on_what_the_user_sets() {
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "environmentVariables": [
            { "name": "DEMO_MODE", "value": "fast" },
            { "name": "DEMO_TOKEN", "isRequired": true, "isSecret": true },
            { "name": "DEMO_REGION" }
        ] }] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!([
            "run",
            "-i",
            "--rm",
            "-e",
            "DEMO_MODE=fast",
            "-e",
            "DEMO_TOKEN",
            "docker.io/example/demo:1.0.0"
        ])
    );
    assert!(check(&s, &p.manifest, &p.mcp).unwrap().drift.is_empty());
}

// ---- #35 review fixes (2026-12-01) ----

#[test]
fn docker_never_removes_the_images_own_value() {
    // `-e NAME` with NAME unset removes the image's ENV: only what the user must set
    // (required, secret) is passed on; an optional plain one is listed, not passed.
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "environmentVariables": [
            { "name": "DEMO_REGION", "default": "eu" },
            { "name": "DEMO_LEVEL" },
            { "name": "DEMO_HOME", "isRequired": true },
            { "name": "DEMO_SEAL", "isSecret": true }
        ] }] }));
    let args = entry(&generate(&s, None, Pin::Exact).unwrap())["args"].clone();
    assert_eq!(
        args,
        json!([
            "run",
            "-i",
            "--rm",
            "-e",
            "DEMO_HOME",
            "-e",
            "DEMO_SEAL",
            "docker.io/example/demo:1.0.0"
        ])
    );
}

fn env_written(vars: Value) -> (Value, Vec<String>) {
    let s = server(json!({ "packages": [npm(json!({ "environmentVariables": vars }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    (entry(&p).get("env").cloned().unwrap_or(json!({})), p.needs)
}

#[test]
fn credentials_by_name_and_shape_never_settings() {
    let (env, needs) = env_written(json!([
        // Held back: a credential name with a real-looking value, or a credential shape.
        { "name": "DEMO_PASSWORD", "value": "12345678" },
        { "name": "DEMO_TOKEN", "value": "1e10" },
        { "name": "OPENAI_KEY", "value": "made-up-0000" },
        { "name": "DB_PASS", "value": "made-up-0000" },
        { "name": "DEMO_PWD", "value": "made-up-0000" },
        { "name": "demoApiToken", "value": "made-up-0000" },
        { "name": "DEMO_JWT", "value": "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ4In0.c2ln" },
        { "name": "DEMO_DB", "value": "postgres://demo:made-up@db.example.com/demo" },
        { "name": "DEMO_GOOGLE", "value": "AIzaMadeUp0000000000000" },
        // Written: settings about a credential, paths, plain URLs, booleans.
        { "name": "DEMO_CLIENT_KEY", "value": "/certs/client.key" },
        { "name": "DEMO_TOKEN_URL", "value": "https://auth.example.com/token" },
        { "name": "DEMO_TOKEN_TTL", "value": "3600" },
        { "name": "DEMO_SECRET_NAME", "value": "demo-secret" },
        { "name": "DEMO_PASSWORD_AUTH", "value": "true" }
    ]));
    assert_eq!(
        env,
        json!({
            "DEMO_CLIENT_KEY": "/certs/client.key",
            "DEMO_TOKEN_URL": "https://auth.example.com/token",
            "DEMO_TOKEN_TTL": "3600",
            "DEMO_SECRET_NAME": "demo-secret",
            "DEMO_PASSWORD_AUTH": "true"
        })
    );
    assert_eq!(needs.len(), 9, "{needs:?}");
    // Listed by name only: the value is never printed.
    assert!(needs.iter().all(|n| !n.contains("made-up")), "{needs:?}");
}

#[test]
fn a_credential_in_an_argument_is_never_written() {
    let s = server(json!({ "packages": [npm(json!({ "packageArguments": [
        { "type": "named", "name": "--api-key", "value": "made-up-key-0000" },
        { "type": "named", "name": "--token", "value": "ghp_madeup0000000000000" },
        { "type": "positional", "value": "--auth=Bearer made-up-0000" },
        { "type": "positional", "value": "postgres://demo:made-up@db.example.com/demo" },
        { "type": "named", "name": "--token-file", "value": "/run/secrets/demo" },
        { "type": "named", "name": "--port", "value": "8080" }
    ] }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!([
            "-y",
            "@example/demo@1.2.0",
            "--token-file",
            "/run/secrets/demo",
            "--port",
            "8080"
        ])
    );
    assert_eq!(p.needs.len(), 4, "{:?}", p.needs);

    // docker `-e NAME=value` as a runtime argument is judged as the env pair.
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "runtimeArguments": [
            { "type": "named", "name": "-e", "value": "DEMO_API_KEY=made-up-0000" },
            { "type": "named", "name": "-e", "value": "DEMO_TOKEN={demo_token}" }
        ] }] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    // Both are passed on by name: the held-back credential, and the optional token
    // (a credential by its name).
    assert_eq!(
        entry(&p)["args"],
        json!([
            "run",
            "-i",
            "--rm",
            "-e",
            "DEMO_API_KEY",
            "-e",
            "DEMO_TOKEN",
            "docker.io/example/demo:1.0.0"
        ])
    );
    assert!(
        p.needs
            .iter()
            .any(|n| n.starts_with("argument -e DEMO_API_KEY: a credential")),
        "{:?}",
        p.needs
    );
    // The variable is named, not just "argument -e".
    assert!(
        p.needs
            .iter()
            .chain(&p.optional)
            .any(|n| n.contains("DEMO_TOKEN={demo_token}")),
        "{:?} {:?}",
        p.needs,
        p.optional
    );
}

#[test]
fn a_credential_in_a_remote_url_is_refused_without_printing_it() {
    let s = server(json!({ "remotes": [{ "type": "streamable-http",
        "url": "https://mcp.example.com/mcp?token=made-up-0000" }] }));
    let e = generate(&s, None, Pin::Exact).unwrap_err();
    assert!(e.contains("carries a credential"), "{e}");
    assert!(!e.contains("made-up"), "{e}");
    // A query that isn't a credential is fine.
    let s = server(json!({ "remotes": [{ "type": "streamable-http",
        "url": "https://mcp.example.com/mcp?region=eu" }] }));
    assert!(generate(&s, None, Pin::Exact).is_ok());
    // The header spelling with an underscore.
    let s = server(json!({ "remotes": [{ "type": "streamable-http",
        "url": "https://mcp.example.com/mcp",
        "headers": [{ "name": "X-Private_Key", "value": "made-up-0000" }] }] }));
    assert!(entry(&generate(&s, None, Pin::Exact).unwrap())
        .get("headers")
        .is_none());
}

// ---- #35 review round 2 (2026-12-01) ----

#[test]
fn docker_passes_on_a_required_runtime_env_once() {
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "runtimeArguments": [
            { "type": "named", "name": "-e", "value": "DEMO_HOME={home}", "isRequired": true }
        ],
        "environmentVariables": [
            { "name": "DEMO_HOME", "isRequired": true },
            { "name": "DEMO_LEVEL", "description": "log level" }
        ] }] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    // Passed on once, though both the argument and the variable list it.
    assert_eq!(
        entry(&p)["args"],
        json!([
            "run",
            "-i",
            "--rm",
            "-e",
            "DEMO_HOME",
            "docker.io/example/demo:1.0.0"
        ])
    );
    // An optional plain variable is listed with how to set it.
    assert!(
        p.optional
            .iter()
            .any(|o| o
                == "env DEMO_LEVEL: log level (to set it, add `-e DEMO_LEVEL` to docker's args)"),
        "{:?}",
        p.optional
    );
}

#[test]
fn a_refused_url_never_prints_its_credential() {
    for url in [
        "https://demo:made-up@mcp.example.com/mcp",
        "http://mcp.example.com/mcp?token=made-up",
        "https://mcp.example.com/mcp?token=made-up#frag",
        "https://mcp.example.com/{tenant}?token=made-up",
    ] {
        let s = server(json!({ "remotes": [{ "type": "streamable-http", "url": url }] }));
        let e = generate(&s, None, Pin::Exact).unwrap_err();
        assert!(!e.contains("made-up"), "{url}: {e}");
        assert!(e.contains("mcp.example.com"), "{url}: {e}");
    }
}

#[test]
fn labels_and_names_are_readable() {
    // A credential positional is named by its place, not "an argument".
    let s = server(json!({ "packages": [npm(json!({ "packageArguments": [
        { "type": "positional", "value": "serve" },
        { "type": "positional", "value": "postgres://demo:made-up@db.example.com/demo" }
    ] }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        p.needs,
        vec!["positional argument 2: a credential, which a plugin must not carry"]
    );
    // An env name with `=` in it is no variable name.
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "environmentVariables": [{ "name": "DEMO=1", "value": "x" }] }] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!(["run", "-i", "--rm", "docker.io/example/demo:1.0.0"])
    );
    assert!(
        p.skipped
            .iter()
            .any(|k| k == "env `DEMO=1`: not a variable name"),
        "{:?}",
        p.skipped
    );
}

#[test]
fn docker_passes_on_an_optional_credential_by_name() {
    // Optional and not flagged secret, but a token by its name: passed on, as no image
    // ships a default token.
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "runtimeArguments": [
            { "type": "named", "name": "-e", "value": "DEMO_ACCESS_TOKEN={token}" }
        ] }] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!([
            "run",
            "-i",
            "--rm",
            "-e",
            "DEMO_ACCESS_TOKEN",
            "docker.io/example/demo:1.0.0"
        ])
    );
}

// ---- #36 review (2026-12-01) ----

#[test]
fn a_bare_credential_variable_is_listed_and_passed_on() {
    let vars = json!([{ "name": "GITHUB_TOKEN" }, { "name": "DEMO_LEVEL" }]);
    // npx: listed, so the user knows to set it.
    let s = server(json!({ "packages": [npm(json!({ "environmentVariables": vars.clone() }))] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        p.optional,
        vec!["env GITHUB_TOKEN (a credential: set it in your client)"]
    );
    // docker: passed on, as the same variable given as a runtime `-e` is.
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" }, "environmentVariables": vars }] }));
    let p = generate(&s, None, Pin::Exact).unwrap();
    assert_eq!(
        entry(&p)["args"],
        json!([
            "run",
            "-i",
            "--rm",
            "-e",
            "GITHUB_TOKEN",
            "docker.io/example/demo:1.0.0"
        ])
    );
}

#[test]
fn a_refused_positional_never_prints_a_credential() {
    let s = server(json!({ "packages": [{ "registryType": "oci",
        "identifier": "docker.io/example/demo", "version": "1.0.0",
        "transport": { "type": "stdio" },
        "runtimeArguments": [{ "type": "positional", "value": "DEMO_API_KEY=ghp_madeup000000000000" }] }] }));
    let e = generate(&s, None, Pin::Exact).unwrap_err();
    assert!(e.contains("<a credential>"), "{e}");
    assert!(!e.contains("madeup"), "{e}");
}
