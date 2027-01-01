//! The groups of a Clash or Stash template and the customer's nodes in them, as PHP Irboard fills them, and what has
//! to hold for the file to be read at all: names that are there once, and nothing that names what is not there.

use super::{
    mihomo::RESERVED_NAMES,
    php::{self, Row, Set},
};
use fancy_regex::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

/// A PHP pattern such as `/^(?!.*IR).*$/iu`, when the text is one (`@preg_match($text, '') !== false`).
pub fn pattern(text: &str) -> Option<Arc<Regex>> {
    static COMPILED: LazyLock<Mutex<HashMap<String, Option<Arc<Regex>>>>> = LazyLock::new(Mutex::default);
    // Most members are names, and those begin with letters or an emoji.
    let (pattern, flags) = split(text)?;
    let mut compiled = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = compiled.get(text) {
        return known.clone();
    }
    if compiled.len() > 1000 {
        compiled.clear();
    }
    let source = format!("{flags}{pattern}");
    let regex = Regex::new(&source).ok().map(Arc::new);
    compiled.insert(text.to_owned(), regex.clone());
    regex
}

/// The inside of a pattern and its modifiers as Rust writes them.
fn split(text: &str) -> Option<(&str, String)> {
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    let open = *text.as_bytes().first()?;
    if !open.is_ascii() || open.is_ascii_alphanumeric() || open == b'\\' || open == 0 {
        return None;
    }
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        other => other,
    };
    let (mut depth, mut end, mut escaped) = (1, None, false);
    for (i, byte) in text.bytes().enumerate().skip(1) {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == close {
            depth -= 1;
            if depth == 0 {
                end = Some(i);
                break;
            }
        } else if byte == open {
            depth += 1;
        }
    }
    let end = end?;
    let mut flags = String::new();
    let mut anchored = "";
    for modifier in text[end + 1..].chars() {
        match modifier {
            'i' | 'm' | 's' | 'x' => flags.push(modifier),
            'A' => anchored = "\\A",
            // Greed, study and captures do not change whether a name matches; names are texts either way.
            'U' | 'S' | 'u' | 'D' | 'X' | 'J' | 'n' | ' ' | '\n' | '\r' => {}
            _ => return None,
        }
    }
    let flags = if flags.is_empty() {
        String::new()
    } else {
        format!("(?{flags})")
    };
    Some((&text[1..end], flags + anchored))
}

fn matches(pattern: &Regex, name: &str) -> bool {
    pattern.is_match(name).unwrap_or(false)
}

/// Names that are taken, and a free one for every node: one name twice, or one of mihomo's own, and the whole profile
/// is refused.
#[derive(Debug)]
pub struct Names(HashSet<String>);

impl Names {
    /// What the template has: its own proxies and its groups.
    pub fn of_template(config: &Value) -> Self {
        let mut names: HashSet<String> = RESERVED_NAMES.iter().map(|name| (*name).to_owned()).collect();
        for section in ["proxies", "proxy-groups"] {
            names.extend(
                entries(config, section)
                    .iter()
                    .filter_map(|entry| entry.get("name"))
                    .map(php::text),
            );
        }
        Self(names)
    }

    /// The name itself, or with a number behind it when it is taken.
    pub fn claim(&mut self, name: &str) -> String {
        let mut free = name.to_owned();
        for number in 2.. {
            if self.0.insert(free.clone()) {
                break;
            }
            free = format!("{name} {number}");
        }
        free
    }
}

fn entries<'a>(config: &'a Value, section: &str) -> &'a [Value] {
    config
        .get(section)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn name_of(entry: &Value) -> &str {
    entry.get("name").and_then(Value::as_str).unwrap_or_default()
}

/// The template with the customer's proxies in it and in its groups.
pub fn fill(mut config: Value, mut nodes: Vec<Row>) -> Value {
    let own = entries(&config, "proxies").to_vec();
    let template = entries(&config, "proxy-groups").to_vec();
    let groups = loop {
        let names: Vec<&str> = nodes
            .iter()
            .filter_map(|node| node.get("name").and_then(Value::as_str))
            .collect();
        let groups = without_empty(template.iter().map(|group| filled(group, &names)).collect());
        let before = nodes.len();
        nodes = with_known_dialers(nodes, &own, &groups);
        if nodes.len() == before {
            break groups;
        }
    };
    let dropped: HashSet<&str> = template
        .iter()
        .map(name_of)
        .filter(|name| !groups.iter().any(|group| name_of(group) == *name))
        .collect();
    let replacement = groups.first().map_or("DIRECT", name_of).to_owned();
    if let Value::Object(config) = &mut config {
        if !dropped.is_empty() {
            redirect(config, &dropped, &replacement);
        }
        let all: Vec<Value> = own.into_iter().chain(nodes.into_iter().map(Value::Object)).collect();
        config.set("proxies", all);
        config.set("proxy-groups", groups);
    }
    config
}

/// The template of the panel's own app with the customer's proxies in it, all of them in every group.
pub fn fill_all(mut config: Value, nodes: Vec<Row>) -> Value {
    let names: Vec<Value> = nodes.iter().filter_map(|node| node.get("name").cloned()).collect();
    let all: Vec<Value> = entries(&config, "proxies")
        .iter()
        .cloned()
        .chain(nodes.into_iter().map(Value::Object))
        .collect();
    let mut groups = entries(&config, "proxy-groups").to_vec();
    for group in groups.iter_mut().filter_map(Value::as_object_mut) {
        let members = match group.get("proxies") {
            Some(Value::Array(members)) => members.iter().chain(&names).cloned().collect(),
            _ => names.clone(),
        };
        group.set("proxies", members);
    }
    if let Value::Object(config) = &mut config {
        config.set("proxies", all);
        config.set("proxy-groups", groups);
    }
    config
}

/// A group with its members: the nodes its patterns match in place of the patterns, or all of them behind what it has
/// when there is no pattern.
fn filled(group: &Value, nodes: &[&str]) -> Value {
    let listed: Vec<Value> = entries(group, "proxies").to_vec();
    let mut members = listed.clone();
    let mut has_pattern = false;
    for member in &listed {
        let Some(pattern) = member.as_str().and_then(pattern) else {
            continue;
        };
        has_pattern = true;
        members.retain(|other| other != member);
        members.extend(
            nodes
                .iter()
                .filter(|name| matches(&pattern, name))
                .map(|name| Value::from(*name)),
        );
    }
    if !has_pattern {
        members.extend(nodes.iter().map(|name| Value::from(*name)));
    }
    let mut group = group.clone();
    if let Value::Object(group) = &mut group {
        group.set("proxies", members);
    }
    group
}

/// Whether a group gets members from elsewhere than its list.
fn has_providers(group: &Value) -> bool {
    ["use", "include-all", "include-all-proxies", "include-all-providers"]
        .iter()
        .any(|option| php::filled(group.get(*option)).is_some())
}

/// Groups nothing is in are left out, and so are their names in other groups, which may leave those empty in turn.
fn without_empty(mut groups: Vec<Value>) -> Vec<Value> {
    loop {
        let (empty, rest): (Vec<Value>, Vec<Value>) = groups
            .into_iter()
            .partition(|group| entries(group, "proxies").is_empty() && !has_providers(group));
        groups = rest;
        if empty.is_empty() {
            return groups;
        }
        let gone: HashSet<&str> = empty.iter().map(name_of).collect();
        for group in &mut groups {
            if let Some(Value::Array(members)) = group.get_mut("proxies") {
                members.retain(|member| member.as_str().is_none_or(|name| !gone.contains(name)));
            }
        }
    }
}

/// Nodes that are dialled through something the profile does not have, or through each other, are left out.
fn with_known_dialers(nodes: Vec<Row>, own: &[Value], groups: &[Value]) -> Vec<Row> {
    let dialer = |node: &Row| php::filled_text(node, &["dialer-proxy"]);
    if nodes.iter().all(|node| dialer(node).is_none()) {
        return nodes;
    }
    let through: HashMap<String, Option<String>> = nodes
        .iter()
        .map(|node| (php::text_of(node, &["name"]), dialer(node)))
        .collect();
    let is_known = |name: &str| {
        through.contains_key(name)
            || RESERVED_NAMES.contains(&name)
            || own.iter().chain(groups).any(|entry| name_of(entry) == name)
    };
    let leads_back = |name: &str| {
        let mut at = name;
        for _ in 0..=through.len() {
            match through.get(at) {
                Some(Some(next)) if next == name => return true,
                Some(Some(next)) => at = next,
                _ => return false,
            }
        }
        false
    };
    let fine =
        |node: &Row| dialer(node).is_none_or(|next| is_known(&next) && !leads_back(&php::text_of(node, &["name"])));
    nodes.iter().filter(|node| fine(node)).cloned().collect()
}

/// Rules that lead to a group which is not there lead to the first one that is.
fn redirect(config: &mut Row, dropped: &HashSet<&str>, replacement: &str) {
    let redirect_all = |rules: &mut Value| {
        for rule in rules.as_array_mut().into_iter().flatten() {
            if let Value::String(text) = rule
                && let Some(changed) = redirected(text, dropped, replacement)
            {
                *text = changed;
            }
        }
    };
    if let Some(rules) = config.get_mut("rules") {
        redirect_all(rules);
    }
    if let Some(Value::Object(sets)) = config.get_mut("sub-rules") {
        sets.values_mut().for_each(redirect_all);
    }
}

fn redirected(rule: &str, dropped: &HashSet<&str>, replacement: &str) -> Option<String> {
    let mut parts: Vec<&str> = rule.split(',').collect();
    let target = parts
        .iter()
        .rposition(|part| !matches!(part.trim(), "no-resolve" | "src"))?;
    if target == 0 || !dropped.contains(parts[target].trim()) {
        return None;
    }
    parts[target] = replacement;
    Some(parts.join(","))
}

/// The template with the site's name where it says `$app_name`. PHP replaces it in the finished text, where a name
/// that YAML wants in quotes breaks the file.
pub fn with_app_name(value: &Value, app: &str) -> Value {
    let named = |text: &str| text.replace("$app_name", app);
    match value {
        Value::String(text) if text.contains("$app_name") => named(text).into(),
        Value::Array(list) => list.iter().map(|value| with_app_name(value, app)).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (named(key), with_app_name(value, app)))
            .collect::<Row>()
            .into(),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nodes(names: &[&str]) -> Vec<Row> {
        names
            .iter()
            .map(|name| Row::from_iter([("name".to_owned(), (*name).into())]))
            .collect()
    }

    #[test]
    fn patterns_are_told_from_names_as_php_does() {
        for name in [
            "🚀 پروکسی",
            "پروکسی",
            "DIRECT",
            "#1 Berlin",
            "(a) b",
            "[IR] Tehran",
            "",
            "\\w",
            "/a",
            "/a/q",
            "/(/",
        ] {
            assert!(pattern(name).is_none(), "{name}");
        }
        let matching = |text: &str, name: &str| matches(&pattern(text).unwrap(), name);
        assert!(matching("/^(?!.*(IR|ایران)).*$/u", "🇩🇪 Berlin") && !matching("/^(?!.*(IR|ایران)).*$/u", "ایران ۱"));
        assert!(matching("/berlin/i", "BERLIN 1") && !matching("/berlin/", "BERLIN 1"));
        assert!(matching("{a{2}}", "baa") && matching(" #^a\\#b#x", "a#b") && matching("/b/A", "b a"));
        assert!(!matching("/b/A", "a b"));
    }

    #[test]
    fn a_group_takes_the_matching_nodes_or_all_of_them() {
        let config = json!({"proxies": null, "proxy-groups": [
            {"name": "All", "proxies": ["Auto", "Iran", "DIRECT"]}, {"name": "Auto", "proxies": []},
            {"name": "Berlin", "proxies": ["/Berlin/", "DIRECT", "/1$/"]}, {"name": "Iran", "proxies": ["/Iran/"]},
            {"name": "Only Iran", "proxies": ["Iran", "/Iran/"]}, {"name": "No list"},
        ], "rules": ["DOMAIN,a.ir,Iran", "IP-CIDR,1.1.1.1/32,Only Iran,no-resolve", "AND,((DOMAIN,b),(NETWORK,udp)),Iran", "MATCH,All"]});
        let filled = fill(config, nodes(&["Berlin 1", "Paris 1"]));
        assert_eq!(
            filled["proxy-groups"],
            json!([
                {"name": "All", "proxies": ["Auto", "DIRECT", "Berlin 1", "Paris 1"]},
                {"name": "Auto", "proxies": ["Berlin 1", "Paris 1"]},
                {"name": "Berlin", "proxies": ["DIRECT", "Berlin 1", "Berlin 1", "Paris 1"]},
                {"name": "No list", "proxies": ["Berlin 1", "Paris 1"]},
            ])
        );
        assert_eq!(
            filled["rules"],
            json!([
                "DOMAIN,a.ir,All",
                "IP-CIDR,1.1.1.1/32,All,no-resolve",
                "AND,((DOMAIN,b),(NETWORK,udp)),All",
                "MATCH,All"
            ])
        );
    }

    #[test]
    fn a_node_is_dialled_only_through_what_is_there() {
        let mut list = nodes(&["a", "b", "c", "d", "e"]);
        for (node, dialer) in [(0, "b"), (1, "a"), (2, "a"), (3, "Auto")] {
            list[node].set("dialer-proxy", dialer);
        }
        let config = json!({"proxy-groups": [{"name": "Auto", "proxies": []}, {"name": "Empty", "proxies": ["/x/"]}]});
        let filled = fill(config, list);
        assert_eq!(
            filled["proxies"],
            json!([{"name": "d", "dialer-proxy": "Auto"}, {"name": "e"}])
        );
        assert_eq!(filled["proxy-groups"], json!([{"name": "Auto", "proxies": ["d", "e"]}]));
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let mut names = Names::of_template(&json!({"proxies": [{"name": "own"}], "proxy-groups": [{"name": "Auto"}]}));
        let given = ["a", "a", "a 2", "a", "Auto", "own", "DIRECT"].map(|name| names.claim(name));
        assert_eq!(given, ["a", "a 2", "a 2 2", "a 3", "Auto 2", "own 2", "DIRECT 2"]);
    }
}
