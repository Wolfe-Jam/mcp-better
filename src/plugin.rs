//! A plugin is packaging: an MCP Registry entry (`server.json`) in, an Agent Plugins
//! 1.0.0 folder (`plugin.json` + `mcp.json`) out, and a drift check between the two.
//!
//! The rules come from the Agent Plugins spec (§5, §7.2, §9): `mcp.json` has no secret
//! field and expands only `${PLUGIN_ROOT}` and `${PLUGIN_DATA}`. So a secret, a value
//! with a `{variable}` in it, or a required input with no value is never written: it is
//! named in [`Plugin::needs`], for the person installing the plugin to set in their client.

use serde_json::{json, Map, Value};

pub const PLUGIN_SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";
pub const MCP_SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json";

/// Which version the server starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    /// The version the registry lists (default): reproducible, and `--check` flags it
    /// once the registry moves on.
    Exact,
    /// `@latest` (`:latest` for OCI): the plugin never needs a bump.
    Latest,
}

/// The way the plugin runs the server, in the order tried by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Npm,
    Pypi,
    Remote,
    Oci,
    Nuget,
}

impl Via {
    pub const ORDER: [Via; 5] = [Via::Npm, Via::Pypi, Via::Remote, Via::Oci, Via::Nuget];

    pub fn parse(s: &str) -> Option<Via> {
        Some(match s {
            "npm" => Via::Npm,
            "pypi" => Via::Pypi,
            "remote" => Via::Remote,
            "oci" => Via::Oci,
            "nuget" => Via::Nuget,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Via::Npm => "npm",
            Via::Pypi => "pypi",
            Via::Remote => "remote",
            Via::Oci => "oci",
            Via::Nuget => "nuget",
        }
    }
}

/// A generated plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    /// The plugin name (§5.5), also the server's key in `mcpServers`.
    pub name: String,
    pub via: Via,
    pub manifest: Value,
    pub mcp: Value,
    /// Inputs the server needs that the plugin can't carry; set them in the client.
    pub needs: Vec<String>,
    /// Optional inputs only the user can supply (secrets, `{variables}`).
    pub optional: Vec<String>,
    /// Packages and remotes not used, and why.
    pub skipped: Vec<String>,
}

/// Last segments too generic to name a plugin alone: `com.notion/mcp` and
/// `com.stripe/mcp` would both be `mcp`.
const GENERIC: [&str; 6] = [
    "mcp",
    "server",
    "mcp-server",
    "server-mcp",
    "mcpserver",
    "mcp.server",
];

/// A plugin name (§5.5) from a registry name: the part after the last `/`, lowercased,
/// anything outside `a-z 0-9 - .` turned into `-`, no `--` or `..`, alphanumeric at both
/// ends, at most 64 characters. A generic last part (`mcp`, `server`, …) gets the
/// publisher in front: `com.notion/mcp` → `notion-mcp`.
pub fn plugin_name(registry_name: &str) -> Result<String, String> {
    let last = registry_name.rsplit('/').next().unwrap_or(registry_name);
    let base = clean_name(last);
    if !GENERIC.contains(&base.as_str()) {
        return named(base, registry_name);
    }
    // The nearest part before the last that isn't generic itself: the segments before
    // the last, then the namespace's labels from the right
    // (`io.github.someone/mcp` → `someone`, `com.notion/mcp` → `notion`,
    // `com.example.mcp/mcp` → `example`).
    let mut segments: Vec<&str> = registry_name.rsplit('/').skip(1).collect();
    let namespace = segments.pop().unwrap_or("");
    let labels = namespace.rsplit('.');
    let owner = segments
        .into_iter()
        .chain(labels)
        .map(clean_name)
        .find(|o| !o.is_empty() && !GENERIC.contains(&o.as_str()));
    match owner {
        Some(owner) => named(clean_name(&format!("{owner}-{last}")), registry_name),
        None => named(base, registry_name),
    }
}

fn named(name: String, registry_name: &str) -> Result<String, String> {
    if name.is_empty() {
        Err(format!("no plugin name can be made from `{registry_name}`"))
    } else {
        Ok(name)
    }
}

/// Lowercase, `a-z 0-9 - .` only, no `--` or `..`, alphanumeric at both ends, ≤ 64.
fn clean_name(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars().flat_map(char::to_lowercase) {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' {
            c
        } else {
            '-'
        };
        let prev = out.chars().last();
        if (c == '-' || c == '.') && matches!(prev, None | Some('-') | Some('.')) {
            continue;
        }
        out.push(c);
    }
    out.truncate(64);
    out.trim_end_matches(['-', '.']).to_string()
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// A `{variable}` the registry would fill in from the user: not expandable in `mcp.json`.
fn templated(s: &str) -> bool {
    s.contains('{') && s.contains('}')
}

/// An input's fixed value: `value`, else `default`; never a secret or a template. An
/// optional environment variable's `default` is what the server does without it, so it
/// isn't written (`optional_default: false`). An argument's always is: dropping an
/// optional positional would shift every positional after it.
enum Input {
    Fixed(String),
    Needed(String),
    /// Optional, but only the user can supply it (a secret or a `{variable}`).
    Optional(String),
    Absent,
}

fn input(v: &Value, label: &str, optional_default: bool) -> Input {
    let required = v
        .get("isRequired")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let secret = v.get("isSecret").and_then(Value::as_bool).unwrap_or(false);
    let what = str_of(v, "description")
        .map(|d| format!("{label}: {d}"))
        .unwrap_or_else(|| label.to_string());
    if secret {
        return if required {
            Input::Needed(format!("{what} (secret)"))
        } else {
            Input::Optional(format!("{what} (secret)"))
        };
    }
    let fixed = str_of(v, "value").or_else(|| {
        if required || optional_default {
            str_of(v, "default")
        } else {
            None
        }
    });
    match fixed {
        Some(s) if !templated(s) => Input::Fixed(s.to_string()),
        _ if required => Input::Needed(what),
        Some(_) => Input::Optional(what),
        None => Input::Absent,
    }
}

/// `runtimeArguments` / `packageArguments` → argv, collecting what can't be written.
/// With `docker`, a `-e NAME=…` the plugin can't write still passes `NAME` on when the
/// user must set it (`-e NAME`), as an environment variable would.
fn args_of(
    list: &[Value],
    docker: bool,
    needs: &mut Vec<String>,
    optional: &mut Vec<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (i, a) in list.iter().enumerate() {
        let named = str_of(a, "type") == Some("named");
        let flag = str_of(a, "name").filter(|_| named);
        // docker `-e NAME=…` / `--env NAME=…`: the variable it sets.
        let var = flag
            .filter(|f| docker && matches!(*f, "-e" | "--env"))
            .and(str_of(a, "value").or_else(|| str_of(a, "default")))
            .and_then(|v| v.split('=').next())
            .filter(|k| !k.is_empty() && !templated(k));
        // A credential by its name counts as secret: no image ships a default token.
        let secret = a.get("isSecret").and_then(Value::as_bool).unwrap_or(false)
            || var.is_some_and(credential_name);
        let label = match (flag, str_of(a, "valueHint")) {
            // `-e NAME={var}`: the value says which variable is meant.
            (Some(n), _) => match (str_of(a, "value").filter(|v| templated(v)), var) {
                (Some(v), _) => format!("argument {n} {v}"),
                (None, Some(k)) => format!("argument {n} {k}"),
                _ => format!("argument {n}"),
            },
            (None, Some(h)) => format!("argument <{h}>"),
            _ => format!("positional argument {}", i + 1),
        };
        let pass_on = |out: &mut Vec<String>| {
            if let (Some(f), Some(k)) = (flag, var) {
                out.push(f.to_string());
                out.push(k.to_string());
            }
        };
        let boolean = str_of(a, "format") == Some("boolean");
        match input(a, &label, true) {
            // A boolean flag is the flag alone when true, and absent when false:
            // `--allow-write false` would be a stray positional to most CLIs.
            Input::Fixed(v) if named && boolean => {
                if v.eq_ignore_ascii_case("true") {
                    if let Some(n) = str_of(a, "name") {
                        out.push(n.to_string());
                    }
                }
            }
            Input::Fixed(v) if credential_arg(flag, &v) => {
                needs.push(format!(
                    "{label}: a credential, which a plugin must not carry"
                ));
                pass_on(&mut out);
            }
            Input::Fixed(v) => {
                if let Some(n) = flag {
                    out.push(n.to_string());
                }
                out.push(v);
            }
            Input::Needed(w) => {
                needs.push(w);
                pass_on(&mut out);
            }
            Input::Optional(w) if secret => {
                optional.push(w);
                pass_on(&mut out);
            }
            // An optional plain one isn't passed on: with NAME unset, `-e NAME` would
            // remove the image's own value.
            Input::Optional(w) => optional.push(match var {
                Some(k) => format!("{w} (to set it, add `-e {k}` to docker's args)"),
                None => w,
            }),
            Input::Absent => {}
        }
    }
    out
}

/// `environmentVariables` → the `(name, value)` pairs a plugin can write, and the names
/// the user must set themselves (required, secret or a held-back credential), collecting
/// what can't be written. A credential is never written, flagged secret or not (§9.2).
fn env_of(
    list: &[Value],
    docker: bool,
    needs: &mut Vec<String>,
    optional: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> (Vec<(String, String)>, Vec<String>) {
    let mut out = Vec::new();
    let mut users = Vec::new();
    for e in list {
        let Some(name) = str_of(e, "name") else {
            continue;
        };
        if name == "PLUGIN_ROOT" || name == "PLUGIN_DATA" {
            skipped.push(format!("env {name}: reserved by Agent Plugins (§9.2)"));
            continue;
        }
        if name.contains(['=', ' ', '\t', '\n']) {
            skipped.push(format!("env `{name}`: not a variable name"));
            continue;
        }
        let secret =
            e.get("isSecret").and_then(Value::as_bool).unwrap_or(false) || credential_name(name);
        // docker: an optional plain one isn't passed on (with NAME unset, `-e NAME`
        // removes the image's own value), so say how to set it.
        let docker_hint = format!(" (to set it, add `-e {name}` to docker's args)");
        match input(e, &format!("env {name}"), false) {
            Input::Fixed(v) if credential_env(name, &v) => {
                needs.push(format!(
                    "env {name}: a credential, which a plugin must not carry (§9.2)"
                ));
                users.push(name.to_string());
            }
            Input::Fixed(v) => out.push((name.to_string(), v)),
            Input::Needed(w) => {
                needs.push(w);
                users.push(name.to_string());
            }
            Input::Optional(w) if secret => {
                optional.push(w);
                users.push(name.to_string());
            }
            Input::Optional(w) if docker => optional.push(format!("{w}{docker_hint}")),
            Input::Optional(w) => optional.push(w),
            Input::Absent => {
                let what = str_of(e, "description")
                    .map(|d| format!("env {name}: {d}"))
                    .unwrap_or_else(|| format!("env {name}"));
                if secret {
                    // A credential by its name: only the user can set it.
                    optional.push(format!("{what} (a credential: set it in your client)"));
                    users.push(name.to_string());
                } else if docker {
                    optional.push(format!("{what}{docker_hint}"));
                }
            }
        }
    }
    (out, users)
}

/// The words of a name: `DEMO_API_KEY`, `demo-api-key`, `demoApiKey` → `demo api key`.
fn words_of(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut prev_lower = false;
    for c in name.trim_start_matches('-').chars() {
        if !c.is_ascii_alphanumeric() {
            words.push(String::new());
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower {
            words.push(String::new());
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        words.last_mut().unwrap().push(c.to_ascii_lowercase());
    }
    words.retain(|w| !w.is_empty());
    words
}

/// A name that holds a credential: `DEMO_API_KEY`, `OPENAI_KEY`, `DB_PASS`, `--token`,
/// `demoApiToken`. Not one that holds something about it: `DEMO_TOKEN_TTL`,
/// `DEMO_KEY_FILE`, `DEMO_SECRET_NAME`, `TOKENIZERS_PARALLELISM`.
fn credential_name(name: &str) -> bool {
    let words = words_of(name);
    let Some(last) = words.last() else {
        return false;
    };
    const ABOUT: [&str; 22] = [
        "url",
        "uri",
        "endpoint",
        "host",
        "port",
        "file",
        "path",
        "dir",
        "ttl",
        "timeout",
        "expiry",
        "expires",
        "expiration",
        "length",
        "size",
        "header",
        "name",
        "id",
        "type",
        "mode",
        "prefix",
        "scope",
    ];
    if ABOUT.contains(&last.as_str()) {
        return false;
    }
    const WORDS: [&str; 16] = [
        "token",
        "tokens",
        "secret",
        "secrets",
        "password",
        "passwd",
        "pass",
        "pwd",
        "apikey",
        "apitoken",
        "accesstoken",
        "authtoken",
        "credential",
        "credentials",
        "pat",
        "privatekey",
    ];
    words.iter().any(|w| WORDS.contains(&w.as_str())) || last == "key"
}

/// A value that plainly isn't a credential: a boolean, a file path, a URL with no
/// user information and no credential in its query.
fn plain_value(value: &str) -> bool {
    let v = value.trim();
    ["true", "false", "yes", "no", "on", "off"]
        .iter()
        .any(|b| v.eq_ignore_ascii_case(b))
        || ["/", "./", "../", "~/", "${"]
            .iter()
            .any(|p| v.starts_with(p))
        || (v.contains("://") && !url_credential(v))
}

/// Does an environment variable carry a credential? Its value looks like one, or its
/// name says it holds one and the value isn't plainly something else.
fn credential_env(name: &str, value: &str) -> bool {
    credential_value(value) || (credential_name(name) && !plain_value(value))
}

/// Does an argument carry a credential? Its value looks like one; a `KEY=value` or
/// `--flag=value` value is judged as that pair (docker `-e DEMO_TOKEN=…`); a named
/// argument by its flag's name.
fn credential_arg(flag: Option<&str>, value: &str) -> bool {
    if credential_value(value) {
        return true;
    }
    if let Some((k, v)) = value.split_once('=') {
        if !k.is_empty() && !k.contains(['/', ' ', ':']) && credential_env(k, v) {
            return true;
        }
    }
    flag.is_some_and(|f| credential_name(f) && !plain_value(value))
}

/// A URL with a password in its user information (`postgres://user:pw@host`) or a
/// credential in its query (`?token=…`).
fn url_credential(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority
        .rsplit_once('@')
        .is_some_and(|(user, _)| user.contains(':'))
    {
        return true;
    }
    rest.split_once('?').is_some_and(|(_, q)| {
        q.split(['&', '#'])
            .filter_map(|kv| kv.split_once('='))
            .any(|(k, v)| !v.is_empty() && credential_name(k))
    })
}

/// A value that is a credential by its own shape: an auth scheme, a well-known token
/// prefix, a JWT, or a URL carrying one.
fn credential_value(value: &str) -> bool {
    let v = value.trim();
    let lower = v.to_ascii_lowercase();
    if ["bearer ", "basic ", "token "]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return true;
    }
    const PREFIXES: [&str; 21] = [
        "sk-",
        "sk_live_",
        "sk_test_",
        "rk_live_",
        "rk_test_",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xapp-",
        "glpat-",
        "npm_",
        "pypi-",
        "hf_",
        "AKIA",
        "AIza",
    ];
    if PREFIXES
        .iter()
        .any(|p| v.starts_with(p) && v.len() >= p.len() + 12)
    {
        return true;
    }
    // A JWT: three base64url parts, the header starting `eyJ` (`{"`).
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() == 3
        && v.starts_with("eyJ")
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
    {
        return true;
    }
    url_credential(v)
}

fn package_via(p: &Value) -> Option<Via> {
    match str_of(p, "registryType")? {
        "npm" => Some(Via::Npm),
        "pypi" => Some(Via::Pypi),
        "oci" => Some(Via::Oci),
        "nuget" => Some(Via::Nuget),
        _ => None,
    }
}

/// A runner flag that makes the runner start another package than the spec after it:
/// `npx -p/--package/-c/--call`, `uvx --from`.
fn takes_over(flag: &str, via: Via) -> bool {
    let name = flag.split('=').next().unwrap_or(flag);
    match via {
        Via::Npm => matches!(name, "-p" | "--package" | "-c" | "--call"),
        Via::Pypi => name == "--from",
        _ => false,
    }
}

/// One package as a stdio server entry, or why not.
fn stdio_entry(
    p: &Value,
    via: Via,
    pin: Pin,
    needs: &mut Vec<String>,
    optional: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Result<Value, String> {
    let rt = str_of(p, "registryType").unwrap_or("?");
    let Some(id) = str_of(p, "identifier") else {
        return Err(format!("{rt}: the package has no identifier"));
    };
    // The package spec goes after the runtime arguments. A positional runtime argument,
    // or `uvx --from`, takes that place: the runner would start something else.
    let runner = match via {
        Via::Npm => "npx",
        Via::Pypi => "uvx",
        Via::Nuget => "dnx",
        Via::Oci => "docker",
        Via::Remote => unreachable!("remotes are not stdio"),
    };
    for a in arr(p, "runtimeArguments") {
        let named = str_of(a, "type") == Some("named");
        let fixed = str_of(a, "value").or_else(|| str_of(a, "default"));
        // The flag itself: a named argument's name, or a positional whose value is a
        // flag (`-y`, `--package=x`). A positional that isn't a flag is a command.
        let flag = if named {
            str_of(a, "name")
        } else {
            fixed.filter(|v| v.starts_with('-'))
        };
        if !named
            && flag.is_none()
            && (fixed.is_some() || a.get("isRequired") == Some(&json!(true)))
        {
            return Err(format!(
                "{rt} {id}: runtimeArguments has a positional `{}`, which {runner} would start in place of the package",
                // Never print a credential, even in a refusal.
                match fixed {
                    Some(v) if credential_arg(None, v) => "<a credential>",
                    Some(v) => v,
                    None => "<value>",
                }
            ));
        }
        if let Some(f) = flag.filter(|f| takes_over(f, via)) {
            return Err(format!(
                "{rt} {id}: runtimeArguments uses `{f}`, so {runner} would start another package than {id}"
            ));
        }
    }
    let version = match pin {
        Pin::Exact => str_of(p, "version"),
        Pin::Latest => None,
    };
    // `npx -y` is already written: drop a runtime `-y` / `--yes`, with any value it carries.
    let runtime_list: Vec<Value> = arr(p, "runtimeArguments")
        .iter()
        .filter(|a| {
            via != Via::Npm || {
                let f = if str_of(a, "type") == Some("named") {
                    str_of(a, "name")
                } else {
                    str_of(a, "value").or_else(|| str_of(a, "default"))
                };
                !matches!(f, Some("-y" | "--yes"))
            }
        })
        .cloned()
        .collect();
    let docker = via == Via::Oci;
    let runtime = args_of(&runtime_list, docker, needs, optional);
    let package = args_of(arr(p, "packageArguments"), false, needs, optional);
    let (env, users_env) = env_of(
        arr(p, "environmentVariables"),
        docker,
        needs,
        optional,
        skipped,
    );

    let (command, mut args): (&str, Vec<String>) = match via {
        Via::Npm => ("npx", vec!["-y".into()]),
        Via::Pypi => ("uvx", vec![]),
        Via::Nuget => ("dnx", vec![]),
        Via::Oci => ("docker", vec!["run".into(), "-i".into(), "--rm".into()]),
        Via::Remote => unreachable!(),
    };
    args.extend(runtime);
    let spec = match via {
        Via::Npm | Via::Nuget => format!("{id}@{}", version.unwrap_or("latest")),
        Via::Pypi => match version {
            Some(v) => format!("{id}=={v}"),
            None => format!("{id}@latest"),
        },
        Via::Oci => {
            // An OCI identifier may carry its own tag or digest.
            let tail = id.rsplit('/').next().unwrap_or(id);
            if tail.contains(':') || tail.contains('@') {
                id.to_string()
            } else {
                format!("{id}:{}", version.unwrap_or("latest"))
            }
        }
        Via::Remote => unreachable!(),
    };
    let mut entry = Map::new();
    entry.insert("type".into(), json!("stdio"));
    entry.insert("command".into(), json!(command));
    if via == Via::Oci {
        // The container gets its environment from `-e`, not from the docker process.
        for (k, v) in &env {
            args.push("-e".into());
            args.push(format!("{k}={v}"));
        }
        // What the user must set in their client reaches docker, not the container:
        // `-e NAME` passes it on. Only those: with NAME unset, `-e NAME` would remove
        // the image's own value.
        for k in &users_env {
            // Once: a runtime `-e NAME` may already pass it on.
            let already = args.windows(2).any(|w| {
                matches!(w[0].as_str(), "-e" | "--env")
                    && (w[1] == *k || w[1].starts_with(&format!("{k}=")))
            });
            if !already {
                args.push("-e".into());
                args.push(k.clone());
            }
        }
        args.push(spec);
        args.extend(package);
    } else {
        args.push(spec);
        if via == Via::Nuget {
            args.push("--yes".into());
        }
        args.extend(package);
        if !env.is_empty() {
            let m: Map<String, Value> = env.into_iter().map(|(k, v)| (k, json!(v))).collect();
            entry.insert("env".into(), Value::Object(m));
        }
    }
    entry.insert("args".into(), json!(args));
    Ok(Value::Object(entry))
}

/// Why a remote URL can't go in `mcp.json` (§7.2.1), or `None` if it can: absolute
/// HTTP(S), no user information, no fragment, HTTPS unless the host is exactly
/// `localhost` or a loopback IP literal (127.0.0.0/8, `[::1]`).
fn url_problem(url: &str) -> Option<&'static str> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Some("not an HTTP(S) URL");
    };
    if url.contains('#') {
        return Some("has a fragment");
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.contains('@') {
        return Some("has user information");
    }
    // Drop a `:port` (digits after the last colon; `[::1]` ends in `]`, not a digit).
    let host = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => h,
        _ => authority,
    };
    if host.is_empty() {
        return Some("has no host");
    }
    if https || host.eq_ignore_ascii_case("localhost") || host == "[::1]" || loopback_v4(host) {
        None
    } else {
        Some("not HTTPS (only a loopback host may use HTTP)")
    }
}

/// `127.a.b.c` with four decimal octets.
fn loopback_v4(host: &str) -> bool {
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets
            .iter()
            .all(|o| !o.is_empty() && o.len() <= 3 && o.parse::<u8>().is_ok())
}

/// An HTTP header name: one RFC 9110 token.
fn header_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
}

/// An HTTP header value: no control characters except tab.
fn header_value_ok(value: &str) -> bool {
    !value.chars().any(|c| c.is_control() && c != '\t')
}

/// A fixed header value that is a credential, which a plugin must not carry (§7.2.1).
fn credential_header(name: &str, value: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "authorization" | "proxy-authorization" | "cookie"
    ) || [
        "api-key",
        "apikey",
        "api_key",
        "auth-key",
        "auth_key",
        "access-key",
        "access_key",
        "private-key",
        "private_key",
        "token",
        "secret",
        "password",
        "credential",
    ]
    .iter()
    .any(|w| n.contains(w))
        || credential_value(value)
}

/// `scheme://host[:port]` of a URL, without user information: safe to print.
fn host_of(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            format!("{scheme}://{host}")
        }
        None => "(not an HTTP(S) URL)".to_string(),
    }
}

/// One remote as a streamable-http / sse entry, or why not.
fn remote_entry(
    r: &Value,
    needs: &mut Vec<String>,
    optional: &mut Vec<String>,
) -> Result<Value, String> {
    let kind = str_of(r, "type").unwrap_or("?");
    if kind != "streamable-http" && kind != "sse" {
        return Err(format!("remote ({kind}): not an Agent Plugins transport"));
    }
    let url = str_of(r, "url").unwrap_or_default();
    // Refusals name the host only: the URL may carry a credential.
    let url_shown = host_of(url);
    let url = &url;
    if templated(url) {
        return Err(format!(
            "remote {url_shown}: the URL has a {{variable}}, which mcp.json can't fill in"
        ));
    }
    if let Some(why) = url_problem(url) {
        return Err(format!("remote {url_shown}: {why}"));
    }
    if url_credential(url) {
        // Name the host only: the URL itself carries the credential.
        return Err(format!(
            "remote {url_shown}: the URL carries a credential, which a plugin must not carry (§7.2.1)"
        ));
    }
    let mut entry = Map::new();
    entry.insert("type".into(), json!(kind));
    entry.insert("url".into(), json!(url));
    let mut headers = Map::new();
    let mut seen: Vec<String> = Vec::new();
    for h in arr(r, "headers") {
        let Some(name) = str_of(h, "name") else {
            continue;
        };
        if !header_name_ok(name) {
            return Err(format!(
                "remote {url_shown}: header name `{name}` is not a valid HTTP header name"
            ));
        }
        let lower = name.to_ascii_lowercase();
        if seen.contains(&lower) {
            return Err(format!(
                "remote {url_shown}: header `{name}` is listed twice (names are case-insensitive)"
            ));
        }
        seen.push(lower);
        match input(h, &format!("header {name}"), false) {
            Input::Fixed(v) if !header_value_ok(&v) => {
                return Err(format!(
                    "remote {url_shown}: header `{name}` has a control character in its value"
                ));
            }
            Input::Fixed(v) if credential_header(name, &v) => needs.push(format!(
                "header {name}: a credential, which a plugin must not carry (§7.2.1)"
            )),
            Input::Fixed(v) => {
                headers.insert(name.to_string(), json!(v));
            }
            Input::Needed(w) => needs.push(w),
            Input::Optional(w) => optional.push(w),
            Input::Absent => {}
        }
    }
    if !headers.is_empty() {
        entry.insert("headers".into(), Value::Object(headers));
    }
    Ok(Value::Object(entry))
}

/// Build the plugin for a registry `server` object (the `server` member of a registry
/// response, or a `server.json`).
pub fn generate(server: &Value, via: Option<Via>, pin: Pin) -> Result<Plugin, String> {
    let reg_name = str_of(server, "name").ok_or("server.json has no `name`")?;
    let name = plugin_name(reg_name)?;
    let mut skipped = Vec::new();

    // Everything the entry offers, in its own order, tagged with how it would run.
    let mut options: Vec<(Via, &Value)> = Vec::new();
    for p in arr(server, "packages") {
        let id = str_of(p, "identifier").unwrap_or("?");
        let rt = str_of(p, "registryType").unwrap_or("?");
        let transport = p
            .pointer("/transport/type")
            .and_then(Value::as_str)
            .unwrap_or("stdio");
        match package_via(p) {
            _ if transport != "stdio" => skipped.push(format!(
                "{rt} {id}: a {transport} package is started by hand, so no plugin can start it"
            )),
            Some(v) => options.push((v, p)),
            None if rt == "cargo" => skipped.push(format!(
                "cargo {id}: crates have no one-command runner (cargo install first)"
            )),
            None if rt == "mcpb" => {
                skipped.push(format!("mcpb {id}: a bundle file, not a command"))
            }
            None => skipped.push(format!("{rt} {id}: no known runner")),
        }
    }
    for r in arr(server, "remotes") {
        options.push((Via::Remote, r));
    }

    let order: Vec<Via> = match via {
        Some(v) => vec![v],
        None => Via::ORDER.to_vec(),
    };
    for want in order {
        for (v, item) in options.iter().filter(|(v, _)| *v == want) {
            let (mut needs, mut optional) = (Vec::new(), Vec::new());
            let built = if *v == Via::Remote {
                remote_entry(item, &mut needs, &mut optional)
            } else {
                stdio_entry(item, *v, pin, &mut needs, &mut optional, &mut skipped)
            };
            let entry = match built {
                Ok(e) => e,
                Err(why) => {
                    skipped.push(why);
                    continue;
                }
            };
            let mut manifest = Map::new();
            manifest.insert("$schema".into(), json!(PLUGIN_SCHEMA));
            manifest.insert("name".into(), json!(name));
            for (to, from) in [
                ("version", "version"),
                ("description", "description"),
                ("homepage", "websiteUrl"),
            ] {
                if let Some(s) = str_of(server, from) {
                    manifest.insert(to.into(), json!(s));
                }
            }
            if let Some(s) = server.pointer("/repository/url").and_then(Value::as_str) {
                manifest.insert("repository".into(), json!(s));
            }
            let mcp = json!({ "$schema": MCP_SCHEMA, "mcpServers": { name.clone(): entry } });
            return Ok(Plugin {
                name,
                via: *v,
                manifest: Value::Object(manifest),
                mcp,
                needs,
                optional,
                skipped,
            });
        }
    }
    let wanted = via.map_or(String::new(), |v| format!(" via {}", v.as_str()));
    if options.is_empty() && skipped.is_empty() {
        skipped.push("the entry lists no packages and no remotes".into());
    }
    let mut msg = format!("`{reg_name}` has nothing a plugin can start{wanted}");
    for s in &skipped {
        msg.push_str(&format!("\n  - {s}"));
    }
    Err(msg)
}

/// Whether an on-disk entry starts the server at `@latest` / `:latest`.
pub fn pin_of(entry: &Value) -> Pin {
    let latest = arr(entry, "args")
        .iter()
        .filter_map(Value::as_str)
        .any(|a| a.ends_with("@latest") || a.ends_with(":latest"));
    if latest {
        Pin::Latest
    } else {
        Pin::Exact
    }
}

/// The plugin's way of running the server, read back from an on-disk entry.
pub fn via_of(entry: &Value) -> Option<Via> {
    match (str_of(entry, "type")?, str_of(entry, "command")) {
        ("streamable-http" | "sse", _) => Some(Via::Remote),
        ("stdio", Some("npx")) => Some(Via::Npm),
        ("stdio", Some("uvx")) => Some(Via::Pypi),
        ("stdio", Some("docker")) => Some(Via::Oci),
        ("stdio", Some("dnx")) => Some(Via::Nuget),
        _ => None,
    }
}

/// What `--check` found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// The `mcpServers` key that runs this registry server.
    pub server: String,
    /// The plugin no longer starts what the registry lists: exit 1.
    pub drift: Vec<String>,
    /// Differences that may be the author's choice: reported, not failed.
    pub notes: Vec<String>,
}

/// `scheme://host[:port]` of a URL.
fn origin(url: &str) -> &str {
    let after = url.find("://").map_or(0, |i| i + 3);
    url[after..]
        .find(['/', '?', '#'])
        .map_or(url, |k| &url[..after + k])
}

/// A package spec token split into identifier and version (tag), e.g.
/// `@scope/pkg@1.2.0`, `pkg==1.0`, `pkg[extra]==1.0`, `ghcr.io/o/img:2.0`.
fn split_spec(tok: &str, via: Via) -> (String, Option<String>) {
    let split_at = |spec: &str, sep: &str| -> (String, Option<String>) {
        // A scoped npm name starts with `@`: the version separator is the last one.
        match spec.rfind(sep).filter(|&k| k > 0) {
            Some(k) => (
                spec[..k].to_string(),
                Some(spec[k + sep.len()..].to_string()),
            ),
            None => (spec.to_string(), None),
        }
    };
    match via {
        Via::Pypi => {
            let (id, v) = if tok.contains("==") {
                split_at(tok, "==")
            } else {
                split_at(tok, "@")
            };
            // Extras don't change which package starts.
            (id.split('[').next().unwrap_or(&id).to_string(), v)
        }
        Via::Oci => {
            // `name[:tag][@digest]`: the digest's own `:` (`sha256:…`) is not a tag.
            let slash = tok.rfind('/').map_or(0, |k| k + 1);
            let tail = &tok[slash..];
            let name_end = tail.find('@').unwrap_or(tail.len());
            let k = tail[..name_end].rfind(':').unwrap_or(name_end);
            if k == tail.len() {
                (tok.to_string(), None)
            } else {
                (
                    tok[..slash + k].to_string(),
                    Some(tok[slash + k + 1..].to_string()),
                )
            }
        }
        _ => split_at(tok, "@"),
    }
}

/// The bare (non-flag) tokens of an on-disk stdio entry that could name its package: for
/// docker, those after `run`, without `-e`/`--env` values.
fn spec_candidates(entry: &Value, via: Via) -> Vec<&str> {
    let args: Vec<&str> = arr(entry, "args")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut out = Vec::new();
    let mut it = args.iter();
    if via == Via::Oci {
        for a in it.by_ref() {
            if *a == "run" {
                break;
            }
        }
    }
    while let Some(a) = it.next() {
        if via == Via::Oci && (*a == "-e" || *a == "--env") {
            it.next();
        } else if !a.starts_with('-') {
            out.push(*a);
        }
    }
    out
}

/// The package an on-disk stdio entry starts. With `want`, the token whose identifier is
/// that one (so `3.12` in `uvx --python 3.12 pkg==1.0` is never read as the package);
/// without it, a best guess for the message.
fn started_package(
    entry: &Value,
    via: Via,
    want: Option<&str>,
) -> Option<(String, Option<String>)> {
    let tokens = spec_candidates(entry, via);
    match want {
        Some(id) => tokens
            .iter()
            .map(|t| split_spec(t, via))
            .find(|(got, _)| got == id),
        None => {
            let looks_like = |t: &&&str| match via {
                Via::Npm | Via::Nuget => t.contains('@') && t.rfind('@') != Some(0),
                Via::Pypi => t.contains("==") || t.contains('@'),
                _ => t.contains('/') || t.contains(':'),
            };
            tokens
                .iter()
                .find(looks_like)
                .or_else(|| {
                    if via == Via::Npm || via == Via::Nuget {
                        None
                    } else {
                        tokens.first()
                    }
                })
                .map(|t| split_spec(t, via))
        }
    }
}

/// The registry identifiers (tag removed) of the packages listed for `via`.
fn registry_ids(server: &Value, via: Via) -> Vec<String> {
    arr(server, "packages")
        .iter()
        .filter(|p| package_via(p) == Some(via))
        .filter_map(|p| str_of(p, "identifier"))
        // As `split_spec` reads it back: no OCI tag or digest, no PyPI extras.
        .map(|i| split_spec(i, via).0)
        .collect()
}

/// The arguments before the package spec `id`, without what doesn't change which server
/// starts (`npx -y`, docker `-e NAME=value`), sorted so flag order doesn't count.
/// `None` when `id` isn't started.
fn before_spec(entry: &Value, via: Via, id: &str) -> Option<Vec<String>> {
    let args: Vec<&str> = arr(entry, "args")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let at = args
        .iter()
        .position(|a| !a.starts_with('-') && split_spec(a, via).0 == id)?;
    let mut out = Vec::new();
    let mut it = args[..at].iter();
    while let Some(a) = it.next() {
        match (via, *a) {
            (Via::Npm, "-y" | "--yes") => {}
            (Via::Oci, "-e" | "--env") => {
                it.next();
            }
            (Via::Oci, a) if a.starts_with("--env=") => {}
            _ => out.push(a.to_string()),
        }
    }
    out.sort();
    Some(out)
}

/// Does this on-disk entry run this registry server?
fn runs(entry: &Value, server: &Value) -> bool {
    match via_of(entry) {
        Some(Via::Remote) => {
            let url = str_of(entry, "url").unwrap_or_default();
            arr(server, "remotes")
                .iter()
                .any(|r| origin(str_of(r, "url").unwrap_or_default()) == origin(url))
        }
        Some(via) => registry_ids(server, via)
            .iter()
            .any(|id| started_package(entry, via, Some(id)).is_some()),
        None => false,
    }
}

/// Compare an on-disk plugin with what the registry lists now, whoever wrote it.
///
/// The server entry is found by its key (the plugin name this tool writes), else as
/// the entry that starts one of the registry's packages or remotes, else as the only
/// entry. **Drift** (exit 1) is what changes which server starts: another runner or
/// package, a pinned version the registry has moved past, a remote on another host,
/// a wrong `$schema`. Everything else that differs from what this tool would write
/// (extra arguments, another path on the same host, the plugin's own version) is a
/// **note**: it may be the author's choice.
pub fn check(server: &Value, manifest: &Value, mcp: &Value) -> Result<Report, String> {
    let reg_name = str_of(server, "name").ok_or("server.json has no `name`")?;
    let name = plugin_name(reg_name)?;
    let servers = mcp
        .get("mcpServers")
        .and_then(Value::as_object)
        .ok_or("mcp.json has no `mcpServers`")?;
    let key = if servers.contains_key(&name) {
        name.clone()
    } else if let Some((k, _)) = servers.iter().find(|(_, e)| runs(e, server)) {
        k.clone()
    } else if servers.len() == 1 {
        servers.keys().next().cloned().unwrap_or_default()
    } else {
        return Err(format!("no server in mcp.json runs `{reg_name}` (looked for `{name}` and for its packages and remotes)"));
    };
    let on_disk = &servers[&key];
    let mut r = Report {
        server: key.clone(),
        ..Report::default()
    };

    for (file, v, want) in [
        ("plugin.json", manifest, PLUGIN_SCHEMA),
        ("mcp.json", mcp, MCP_SCHEMA),
    ] {
        if v.get("$schema").and_then(Value::as_str) != Some(want) {
            r.drift.push(format!("{file} $schema: expected {want}"));
        }
    }

    let Some(via) = via_of(on_disk) else {
        // Not npx, uvx, docker, dnx or a remote: nothing here says it starts the
        // registry's server, so "no drift" would be a claim this check can't make.
        r.drift.push(format!(
            "`{key}` starts `{}`, not a runner for anything the registry lists",
            str_of(on_disk, "command").unwrap_or("?")
        ));
        return Ok(r);
    };
    // The pin is the package spec's own: `@latest` on another argument says nothing.
    let pin = match registry_ids(server, via)
        .iter()
        .find_map(|id| started_package(on_disk, via, Some(id)))
    {
        Some((_, ver)) if via != Via::Remote => {
            if ver.as_deref() == Some("latest") {
                Pin::Latest
            } else {
                Pin::Exact
            }
        }
        _ => pin_of(on_disk),
    };
    match generate(server, Some(via), pin) {
        Err(_) => r.drift.push(format!(
            "`{key}` runs via {}, but the registry lists nothing for that now",
            via.as_str()
        )),
        Ok(want) => {
            let expected = &want.mcp["mcpServers"][&want.name];
            if via == Via::Remote {
                let (got, exp) = (
                    str_of(on_disk, "url").unwrap_or_default(),
                    str_of(expected, "url").unwrap_or_default(),
                );
                let listed = arr(server, "remotes")
                    .iter()
                    .filter_map(|x| str_of(x, "url"))
                    .any(|u| u == got);
                if str_of(on_disk, "type") != str_of(expected, "type") && !listed {
                    r.drift.push(format!(
                        "`{key}` type {}, registry lists {}",
                        on_disk["type"], expected["type"]
                    ));
                }
                if !listed {
                    if origin(got) == origin(exp) {
                        r.notes.push(format!(
                            "`{key}` url {got}: same host, but the registry lists {exp}"
                        ));
                    } else {
                        r.drift
                            .push(format!("`{key}` url {got}: the registry lists {exp}"));
                    }
                }
            } else {
                // The registry's package, as the expected entry starts it.
                let exp = registry_ids(server, via)
                    .into_iter()
                    .find_map(|id| started_package(expected, via, Some(&id)));
                let Some((eid, ever)) = exp else {
                    r.drift.push(format!(
                        "`{key}`: the registry's package for {} can't be read, so no-drift can't be claimed",
                        via.as_str()
                    ));
                    return Ok(r);
                };
                {
                    match started_package(on_disk, via, Some(&eid)) {
                        Some((gid, gver)) => {
                            // What runs before the spec can start something else
                            // (`uvx other-pkg demo`, `docker run … other/image demo`).
                            let (got, want) = (
                                before_spec(on_disk, via, &eid).unwrap_or_default(),
                                before_spec(expected, via, &eid).unwrap_or_default(),
                            );
                            if got != want {
                                r.drift.push(format!(
                                    "`{key}` passes {got:?} to {} before {gid}, the registry's entry {want:?}",
                                    via.as_str()
                                ));
                            }
                            if pin == Pin::Exact && gver != ever {
                                r.drift.push(format!(
                                    "`{key}` pins {gid} {}, registry now {}",
                                    gver.as_deref().unwrap_or("(no version)"),
                                    ever.as_deref().unwrap_or("(no version)")
                                ));
                            }
                        }
                        None => r.drift.push(format!(
                            "`{key}` starts {}, registry lists {eid}",
                            started_package(on_disk, via, None)
                                .map_or("an unreadable package".to_string(), |(g, _)| g)
                        )),
                    }
                }
                // `npx --package X` installs X, whatever the spec after it says.
                if via == Via::Npm {
                    for a in arr(on_disk, "args").iter().filter_map(Value::as_str) {
                        let adds = a == "-p" || a == "--package" || a.starts_with("--package=");
                        let listed = arr(expected, "args").iter().any(|e| e == a);
                        if adds && !listed {
                            r.drift.push(format!(
                                "`{key}` passes `{a}` to npx, which installs another package"
                            ));
                        }
                    }
                }
                for field in ["args", "env"] {
                    if on_disk.get(field) != expected.get(field) && r.drift.is_empty() {
                        r.notes.push(format!(
                            "`{key}` {field} {}, from the registry {}",
                            on_disk.get(field).map_or("(none)".into(), Value::to_string),
                            expected
                                .get(field)
                                .map_or("(none)".into(), Value::to_string)
                        ));
                    }
                }
            }
        }
    }
    if let (Some(got), Some(server_v)) = (str_of(manifest, "version"), str_of(server, "version")) {
        if got != server_v && pin == Pin::Exact {
            r.notes.push(format!(
                "plugin.json version {got}, server {server_v} (the plugin's version is yours)"
            ));
        }
    }
    Ok(r)
}

/// The order keys are written in: the spec's own order, `$schema` and `type` first.
const KEY_ORDER: [&str; 17] = [
    "$schema",
    "name",
    "version",
    "description",
    "author",
    "homepage",
    "repository",
    "license",
    "keywords",
    "mcpServers",
    "type",
    "command",
    "args",
    "env",
    "cwd",
    "url",
    "headers",
];

/// Pretty JSON (two spaces, trailing newline) with keys in [`KEY_ORDER`], the rest after
/// in their own order. `serde_json`'s map is sorted, which would put `args` before `type`.
pub fn to_json(v: &Value) -> String {
    fn write(v: &Value, indent: usize, out: &mut String) {
        let pad = |n: usize| "  ".repeat(n);
        match v {
            Value::Object(m) if !m.is_empty() => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort_by_key(|k| {
                    KEY_ORDER
                        .iter()
                        .position(|o| o == k)
                        .unwrap_or(KEY_ORDER.len())
                });
                out.push_str("{\n");
                for (i, k) in keys.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    out.push_str(&Value::String((*k).clone()).to_string());
                    out.push_str(": ");
                    write(&m[*k], indent + 1, out);
                    out.push_str(if i + 1 < keys.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(indent));
                out.push('}');
            }
            Value::Array(a) if !a.is_empty() => {
                out.push_str("[\n");
                for (i, x) in a.iter().enumerate() {
                    out.push_str(&pad(indent + 1));
                    write(x, indent + 1, out);
                    out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(indent));
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    write(v, 0, &mut out);
    out.push('\n');
    out
}
