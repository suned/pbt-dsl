//! Route keys, `"<METHOD> <path>"`, and which route a request takes, with API Gateway's precedence: a path
//! without parameters before one with, a parameter before a greedy one, and a method before `ANY`.

use std::fmt;

const METHODS: [&str; 8] = [
    "ANY", "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    Any,
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Literal(String),
    /// `{name}`: one segment.
    Parameter(String),
    /// `{name+}`: the rest of the path, one segment or more; only the last.
    Greedy(String),
}

/// The values of a route's path parameters, by name.
pub type Parameters = Vec<(String, String)>;

/// How specific a path is, segment by segment: lower is more specific.
type Rank = Vec<u8>;

/// A route's path, as its key writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path(Vec<Segment>);

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("/");
        }
        for s in &self.0 {
            match s {
                Segment::Literal(l) => write!(f, "/{l}")?,
                Segment::Parameter(p) => write!(f, "/{{{p}}}")?,
                Segment::Greedy(p) => write!(f, "/{{{p}+}}")?,
            }
        }
        Ok(())
    }
}

/// A REST or HTTP API's route key.
pub fn parse_key(key: &str) -> Result<(Method, Path), String> {
    let help =
        "a route's `key` is \"<METHOD> <path>\", such as \"ANY /{proxy+}\" or \"GET /users/{id}\"";
    let (method, path) = key.split_once(' ').ok_or(help)?;
    if !METHODS.contains(&method) {
        return Err(format!("{help}; the methods are {}", METHODS.join(", ")));
    }
    let method = if method == "ANY" {
        Method::Any
    } else {
        Method::Named(method.to_string())
    };
    let rest = path.strip_prefix('/').ok_or(help)?;
    let mut segments = Vec::new();
    if !rest.is_empty() {
        let parts: Vec<&str> = rest.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            let segment = match part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
                Some(name) => match name.strip_suffix('+') {
                    Some(name) if i + 1 == parts.len() && valid_name(name) => {
                        Segment::Greedy(name.to_string())
                    }
                    Some(_) => {
                        return Err(format!(
                            "{help}; a greedy parameter, such as {{proxy+}}, is the path's last segment"
                        ));
                    }
                    None if valid_name(name) => Segment::Parameter(name.to_string()),
                    None => return Err(format!("{help}; `{part}` is not a parameter's name")),
                },
                None if !part.is_empty() && !part.contains(['{', '}']) => {
                    Segment::Literal(part.to_string())
                }
                None => return Err(format!("{help}; `{path}` has an empty or broken segment")),
            };
            segments.push(segment);
        }
    }
    Ok((method, Path(segments)))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Path {
    /// The parameters' values if `path` matches, and how specific the match is: lower is more specific.
    fn matches(&self, path: &str) -> Option<(Parameters, Rank)> {
        let rest = path.strip_prefix('/').unwrap_or(path);
        let parts: Vec<&str> = if rest.is_empty() {
            Vec::new()
        } else {
            rest.split('/').collect()
        };
        let mut params = Vec::new();
        let mut rank = Vec::new();
        let mut i = 0;
        for s in &self.0 {
            match s {
                Segment::Literal(l) => {
                    if parts.get(i) != Some(&l.as_str()) {
                        return None;
                    }
                    rank.push(0);
                    i += 1;
                }
                Segment::Parameter(p) => {
                    let v = parts.get(i).filter(|v| !v.is_empty())?;
                    params.push((p.clone(), v.to_string()));
                    rank.push(1);
                    i += 1;
                }
                Segment::Greedy(p) => {
                    if i >= parts.len() {
                        return None;
                    }
                    params.push((p.clone(), parts[i..].join("/")));
                    rank.push(2);
                    i = parts.len();
                }
            }
        }
        (i == parts.len()).then_some((params, rank))
    }
}

/// The route a request with `method` and `path` takes, and its parameters' values: the most specific path
/// that matches, then its route for the method, or else for `ANY`. `None` when no path matches, or the one
/// that does has no route for the method.
pub fn choose<'a, R>(
    routes: impl Iterator<Item = &'a R>,
    key: impl Fn(&R) -> (&Method, &Path),
    method: &str,
    path: &str,
) -> Option<(&'a R, Parameters)>
where
    R: 'a,
{
    let mut matching: Vec<(&R, Parameters, Rank)> = routes
        .filter_map(|r| {
            let (_, p) = key(r);
            p.matches(path).map(|(params, rank)| (r, params, rank))
        })
        .collect();
    let best = matching.iter().map(|(_, _, rank)| rank.clone()).min()?;
    matching.retain(|(_, _, rank)| *rank == best);
    let pick = |want: &dyn Fn(&Method) -> bool| {
        matching
            .iter()
            .find(|(r, _, _)| want(key(r).0))
            .map(|(r, params, _)| (*r, params.clone()))
    };
    pick(&|m| *m == Method::Named(method.to_string())).or_else(|| pick(&|m| *m == Method::Any))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(key: &str) -> (Method, Path) {
        parse_key(key).unwrap()
    }

    fn chosen(routes: &[(Method, Path)], method: &str, path: &str) -> Option<String> {
        choose(routes.iter(), |(m, p)| (m, p), method, path).map(|((m, p), params)| {
            let m = match m {
                Method::Any => "ANY".to_string(),
                Method::Named(n) => n.clone(),
            };
            let params: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("{m} {p} {}", params.join(","))
        })
    }

    #[test]
    fn the_most_specific_route_is_taken() {
        let routes = [
            route("ANY /"),
            route("ANY /{proxy+}"),
            route("OPTIONS /{proxy+}"),
            route("GET /users/{id}"),
            route("GET /users/me"),
        ];
        assert_eq!(chosen(&routes, "GET", "/").as_deref(), Some("ANY / "));
        assert_eq!(
            chosen(&routes, "POST", "/graphql").as_deref(),
            Some("ANY /{proxy+} proxy=graphql")
        );
        assert_eq!(
            chosen(&routes, "OPTIONS", "/a/b").as_deref(),
            Some("OPTIONS /{proxy+} proxy=a/b")
        );
        assert_eq!(
            chosen(&routes, "GET", "/users/7").as_deref(),
            Some("GET /users/{id} id=7")
        );
        assert_eq!(
            chosen(&routes, "GET", "/users/me").as_deref(),
            Some("GET /users/me ")
        );
        // The most specific path has no route for the method.
        assert_eq!(chosen(&routes, "DELETE", "/users/7"), None);
    }

    #[test]
    fn without_a_greedy_route_a_path_may_match_nothing() {
        let routes = [route("GET /health")];
        assert_eq!(chosen(&routes, "GET", "/"), None);
        assert_eq!(chosen(&routes, "GET", "/health/x"), None);
    }

    #[test]
    fn a_broken_key_is_refused() {
        for key in [
            "/x",
            "FETCH /x",
            "GET x",
            "GET /{a+}/b",
            "GET /a//b",
            "GET /{}",
        ] {
            assert!(parse_key(key).is_err(), "{key}");
        }
    }
}
