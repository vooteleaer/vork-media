//! The API's operations and the router that finds one for a request.

use std::collections::HashMap;

use regex::Regex;

/// Where a parameter goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Path,
    Query,
    Header,
}

/// One parameter of an operation; `ty` is the spec's type, as text
/// (`string:uuid`, `[ItemFields]`, a schema's name).
#[derive(Debug, Clone, Copy)]
pub struct Param {
    pub name: &'static str,
    pub place: Place,
    pub required: bool,
    pub ty: &'static str,
}

/// One operation of the API, as its OpenAPI description gives it.
#[derive(Debug, Clone, Copy)]
pub struct Operation {
    /// The spec's `operationId`, e.g. `GetItems`.
    pub id: &'static str,
    pub method: &'static str,
    /// The path template, e.g. `/Items/{itemId}/Images/{imageType}`.
    pub path: &'static str,
    /// The spec's first tag, e.g. `Items`.
    pub tag: &'static str,
    /// In Jellyfin's OpenAPI description; `false`: from spec/extra.json,
    /// operations clients use that the description leaves out.
    pub documented: bool,
    /// Needs an authenticated user.
    pub auth: bool,
    pub deprecated: bool,
    pub params: &'static [Param],
    /// The request body's type, if it takes one.
    pub body: Option<&'static str>,
    /// The answer's type (a schema, or a media type for streams); `""` for
    /// an empty answer (204).
    pub response: Option<&'static str>,
}

/// A request matched to an operation, with its path parameters.
#[derive(Debug, Clone)]
pub struct Matched {
    pub op: &'static Operation,
    /// Path parameters by their name in the template (case as there).
    pub path: HashMap<&'static str, String>,
}

/// Finds the operation for a method and path, without regard to case.
///
/// Where several templates match (`/Items/Latest` and `/Items/{itemId}`), the
/// one with more literal text wins, as in ASP.NET routing.
pub struct Router {
    routes: Vec<(Regex, Vec<&'static str>, &'static Operation)>,
}

impl Router {
    pub fn new(ops: &'static [Operation]) -> Router {
        let mut routes: Vec<(usize, Regex, Vec<&'static str>, &'static Operation)> = ops
            .iter()
            .map(|op| {
                let (re, names, literal) = template(op.path);
                (literal, re, names, op)
            })
            .collect();
        routes.sort_by(|a, b| b.0.cmp(&a.0));
        Router { routes: routes.into_iter().map(|(_, re, names, op)| (re, names, op)).collect() }
    }

    /// The operation for `method` and `path` (no query, base URL removed).
    /// `Err(true)`: the path exists for another method.
    pub fn find(&self, method: &str, path: &str) -> Result<Matched, bool> {
        let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
        let mut other_method = false;
        for (re, names, op) in &self.routes {
            let Some(caps) = re.captures(path) else { continue };
            if !op.method.eq_ignore_ascii_case(method) {
                other_method = true;
                continue;
            }
            let mut params = HashMap::new();
            for (i, name) in names.iter().enumerate() {
                if let Some(m) = caps.get(i + 1) {
                    params.insert(*name, percent_decode(m.as_str()));
                }
            }
            return Ok(Matched { op, path: params });
        }
        Err(other_method)
    }
}

/// A path template as a case-insensitive regex, its parameter names in
/// order, and how much literal text it has.
fn template(path: &'static str) -> (Regex, Vec<&'static str>, usize) {
    let mut re = String::from("(?i)^");
    let mut names = Vec::new();
    let mut literal = 0;
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let lit = &rest[..open];
        literal += lit.len();
        re.push_str(&regex::escape(lit));
        let close = open + rest[open..].find('}').expect("closed parameter");
        names.push(&rest[open + 1..close]);
        rest = &rest[close + 1..];
        // A parameter followed by `.` in the same segment (`{segmentId}.{container}`)
        // stops at the last dot; otherwise it takes the rest of the segment.
        re.push_str(if rest.starts_with('.') { "([^/]+)" } else { "([^/]+?)" });
    }
    literal += rest.len();
    re.push_str(&regex::escape(rest));
    re.push('$');
    (Regex::new(&re).expect("template regex"), names, literal)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OPERATIONS;

    fn find(m: &str, p: &str) -> Option<(&'static str, HashMap<&'static str, String>)> {
        Router::new(OPERATIONS).find(m, p).ok().map(|x| (x.op.id, x.path))
    }

    #[test]
    fn every_operation_has_a_unique_id() {
        let mut ids: Vec<_> = OPERATIONS.iter().map(|o| o.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), OPERATIONS.len());
    }

    #[test]
    fn literal_beats_parameter_and_case_is_ignored() {
        assert_eq!(find("GET", "/Items/Latest").unwrap().0, "GetLatestMedia");
        assert_eq!(find("GET", "/items/latest").unwrap().0, "GetLatestMedia");
        let (id, p) = find("GET", "/Items/f485db50577b4d68a34d422fdc8c34bf").unwrap();
        assert_eq!(id, "GetItem");
        assert_eq!(p["itemId"], "f485db50577b4d68a34d422fdc8c34bf");
        assert_eq!(find("GET", "/users/public").unwrap().0, "GetPublicUsers");
    }

    #[test]
    fn mixed_segments() {
        let (id, p) = find("GET", "/Videos/0123456789abcdef0123456789abcdef/stream.mkv").unwrap();
        assert_eq!(id, "GetVideoStreamByContainer");
        assert_eq!(p["container"], "mkv");
        let (_, p) = find("GET", "/videos/0123456789abcdef0123456789abcdef/hls1/main/12.mp4").unwrap();
        assert_eq!(p["segmentId"], "12");
        assert_eq!(p["container"], "mp4");
    }

    #[test]
    fn wrong_method_is_told_apart() {
        assert!(matches!(Router::new(OPERATIONS).find("DELETE", "/System/Info/Public"), Err(true)));
        assert!(matches!(Router::new(OPERATIONS).find("GET", "/No/Such/Thing"), Err(false)));
    }
}
