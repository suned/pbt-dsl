//! Amazon Cognito user pools, imitated (ADR 0049). It is written against `pbt-imitation` and nothing else,
//! as a user's imitation would be.
//!
//! A pool has users, which the specification creates, and app clients, through which it signs them in as
//! an app does. The tokens it issues are JSON Web Tokens signed with RS256, by two keys for each pool, one
//! for ID tokens and one for access tokens, made from the pool's id, so that a replay signs the same; their
//! issuer is the pool's id under the address the specification puts the imitation at, where the keys are
//! served, as on AWS. `forge` makes a token the pool would not accept from one it issued, with one defect
//! the test case chooses.
//!
//! Services reach the pools through Cognito's API (`api`), which creates, reads and changes users and signs
//! them in, and whose calls that change a pool are observed. Custom authentication and the triggers, and
//! `check` for other imitations, come in later steps of ADR 0049's order of work.

mod api;
mod jwt;

use std::collections::BTreeMap;

use pbt_imitation::{
    Answer, At, ChoicePoint, Chooser, Declaration, Field, Handled, Imitation, Instance,
    Observation, Observed, Operation, Performed, Refusal, Request, RequestId, Resource,
    ResourceKind, Setting, StateType, Type, Val,
};
use serde_json::{Value as Json, json};

pub struct Cognito {
    declaration: Declaration,
}

impl Default for Cognito {
    fn default() -> Self {
        Self::new()
    }
}

/// The flows a client may allow, as a specification writes them.
const FLOWS: [&str; 4] = [
    "user_password",
    "admin_user_password",
    "custom_auth",
    "refresh_token",
];

/// The defects a forged token has, by the value of the choice point `defect`, as the report names them.
const DEFECTS: [&str; 6] = [
    "forged: claim changed",
    "forged: unknown key",
    "forged: alg none",
    "forged: hmac with the public key",
    "forged: another pool",
    "forged: expired",
];

const HOUR: i64 = 3_600_000;

impl Cognito {
    pub fn new() -> Cognito {
        let setting = |name, ty, default: Option<Val>| Setting {
            name,
            ty,
            default,
            required: false,
        };
        let field = |name, ty, required| Field { name, ty, required };
        let signed_in = || {
            vec![
                field("signed_in", Type::Bool, true),
                field("id_token", Type::Text, true),
                field("access_token", Type::Text, true),
                field("refresh_token", Type::Text, true),
                field("challenges", Type::Json, true),
            ]
        };
        let observation = |name, fields| Observation {
            name,
            head: Vec::new(),
            place: "to",
            fields,
        };
        let operation = |name, place, fields, results| Operation {
            name,
            head: Vec::new(),
            place,
            fields,
            delivers: false,
            results,
        };
        Cognito {
            declaration: Declaration {
                name: "cognito",
                adapter: "http",
                handle: "user",
                settings: vec![
                    setting("region", Type::Text, Some(Val::Text("eu-west-1".into()))),
                    setting(
                        "account",
                        Type::Text,
                        Some(Val::Text("000000000000".into())),
                    ),
                ],
                resources: vec![
                    ResourceKind {
                        name: "user_pool",
                        // By default `<region>_<name>`.
                        settings: vec![setting("id", Type::Text, None)],
                        state: "the pool's users, in the order they were created",
                        state_type: StateType::Bodies,
                        entry: false,
                    },
                    ResourceKind {
                        name: "client",
                        settings: vec![
                            Setting {
                                name: "pool",
                                ty: Type::Resource(&["user_pool"]),
                                default: None,
                                required: true,
                            },
                            // By default the resource's name.
                            setting("id", Type::Text, None),
                            setting(
                                "auth_flows",
                                Type::Json,
                                Some(Val::List(
                                    FLOWS.iter().map(|f| Val::Text(f.to_string())).collect(),
                                )),
                            ),
                            setting(
                                "id_token_validity",
                                Type::Duration,
                                Some(Val::Duration(HOUR)),
                            ),
                            setting(
                                "access_token_validity",
                                Type::Duration,
                                Some(Val::Duration(HOUR)),
                            ),
                            setting(
                                "refresh_token_validity",
                                Type::Duration,
                                Some(Val::Duration(720 * HOUR)),
                            ),
                        ],
                        state: "nothing: a client's users are its pool's",
                        state_type: StateType::Bodies,
                        entry: false,
                    },
                ],
                operations: vec![
                    operation(
                        "create_user",
                        "to",
                        vec![
                            field("username", Type::Text, true),
                            field("password", Type::Text, false),
                            field("attributes", Type::Json, false),
                            field("groups", Type::Json, false),
                        ],
                        vec![
                            field("created", Type::Bool, true),
                            field("sub", Type::Text, true),
                        ],
                    ),
                    operation(
                        "sign_in",
                        "to",
                        vec![
                            field("username", Type::Text, true),
                            field("password", Type::Text, false),
                            field("answers", Type::Json, false),
                        ],
                        signed_in(),
                    ),
                    operation(
                        "refresh",
                        "to",
                        vec![field("token", Type::Text, true)],
                        signed_in(),
                    ),
                    operation(
                        "sign_out",
                        "to",
                        vec![field("token", Type::Text, true)],
                        Vec::new(),
                    ),
                    operation(
                        "forge",
                        "from",
                        vec![field("token", Type::Text, true)],
                        vec![field("token", Type::Text, true)],
                    ),
                    // What an authorizer of another imitation asks (ADR 0048, 0049).
                    operation(
                        "check",
                        "to",
                        vec![
                            field("token", Type::Text, true),
                            field("token_use", Type::Text, false),
                        ],
                        vec![
                            field("accepted", Type::Bool, true),
                            field("claims", Type::Json, true),
                        ],
                    ),
                ],
                observations: vec![
                    observation(
                        "create_user",
                        vec![
                            field("username", Type::Text, true),
                            field("attributes", Type::Json, false),
                            field("groups", Type::Json, false),
                        ],
                    ),
                    observation(
                        "update_user",
                        vec![
                            field("username", Type::Text, true),
                            field("attributes", Type::Json, false),
                        ],
                    ),
                    observation("delete_user", vec![field("username", Type::Text, true)]),
                    observation("sign_out", vec![field("username", Type::Text, true)]),
                ],
                choice_points: vec![ChoicePoint {
                    name: "defect",
                    description: "the one defect of a forged token: 0 a claim changed after signing, 1 an unknown key, 2 alg none, 3 HMAC with the public key, 4 another pool's, 5 expired",
                }],
            },
        }
    }
}

fn text(settings: &[(String, Val)], name: &str) -> Option<String> {
    settings.iter().find_map(|(n, v)| match v {
        Val::Text(t) if n == name => Some(t.clone()),
        _ => None,
    })
}

fn duration(settings: &[(String, Val)], name: &str, default: i64) -> i64 {
    settings
        .iter()
        .find_map(|(n, v)| match v {
            Val::Duration(d) if n == name => Some(*d),
            _ => None,
        })
        .unwrap_or(default)
}

impl Imitation for Cognito {
    fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    fn create(
        &self,
        at: &At,
        settings: &[(String, Val)],
        resources: &[Resource],
    ) -> Result<Box<dyn Instance>, String> {
        let region = text(settings, "region").unwrap_or_else(|| "eu-west-1".into());
        let mut pools: BTreeMap<String, Pool> = BTreeMap::new();
        for r in resources.iter().filter(|r| r.kind == "user_pool") {
            let id = text(&r.settings, "id").unwrap_or_else(|| format!("{region}_{}", r.name));
            let valid = id.strip_prefix(&format!("{region}_")).is_some_and(|rest| {
                !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric())
            });
            if !valid {
                return Err(format!(
                    "the user pool `{}`'s id is `<region>_<letters and digits>` in its region, {region}, such as `{region}_{}`; `{id}` is not",
                    r.name,
                    r.name.replace(|c: char| !c.is_ascii_alphanumeric(), "")
                ));
            }
            if let Some((other, _)) = pools.iter().find(|(_, p)| p.id == id) {
                return Err(format!(
                    "the user pools `{other}` and `{}` have the same id, `{id}`",
                    r.name
                ));
            }
            pools.insert(
                r.name.clone(),
                Pool {
                    id,
                    users: Vec::new(),
                    created: 0,
                },
            );
        }
        let mut clients: BTreeMap<String, Client> = BTreeMap::new();
        for r in resources.iter().filter(|r| r.kind == "client") {
            let pool = text(&r.settings, "pool").expect("a required setting");
            let id = text(&r.settings, "id").unwrap_or_else(|| r.name.clone());
            if let Some((other, _)) = clients.iter().find(|(_, c)| c.id == id) {
                return Err(format!(
                    "the clients `{other}` and `{}` have the same id, `{id}`",
                    r.name
                ));
            }
            let flows = match r.settings.iter().find(|(n, _)| n == "auth_flows") {
                Some((_, Val::List(items))) => items
                    .iter()
                    .map(|f| match f {
                        Val::Text(t) if FLOWS.contains(&t.as_str()) => Ok(t.clone()),
                        other => Err(format!(
                            "the client `{}`'s `auth_flows` are among \"user_password\", \"admin_user_password\", \"custom_auth\" and \"refresh_token\"; {} is not one",
                            r.name,
                            other.to_json()
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                Some(_) => {
                    return Err(format!(
                        "the client `{}`'s `auth_flows` is a list, such as [\"user_password\"]",
                        r.name
                    ));
                }
                None => FLOWS.iter().map(|f| f.to_string()).collect(),
            };
            clients.insert(
                r.name.clone(),
                Client {
                    pool,
                    id,
                    flows,
                    id_validity: duration(&r.settings, "id_token_validity", HOUR),
                    access_validity: duration(&r.settings, "access_token_validity", HOUR),
                    refresh_validity: duration(&r.settings, "refresh_token_validity", 720 * HOUR),
                },
            );
        }
        Ok(Box::new(State {
            origin: at.origin(),
            region,
            pools,
            clients,
            issued: 0,
            refresh: BTreeMap::new(),
            sessions: BTreeMap::new(),
            sessions_made: 0,
            observed: Vec::new(),
        }))
    }
}

#[derive(Debug, Clone)]
struct Pool {
    id: String,
    users: Vec<User>,
    /// How many users it has had, deleted ones too: what the next `sub` is made from.
    created: usize,
}

#[derive(Debug, Clone)]
struct User {
    username: String,
    sub: String,
    password: Option<String>,
    status: Status,
    /// As Cognito keeps them: text.
    attributes: BTreeMap<String, String>,
    groups: Vec<String>,
    enabled: bool,
    /// When the user last signed out everywhere, in milliseconds.
    signed_out: Option<i64>,
    /// When the user was created and last changed, in milliseconds.
    created: i64,
    modified: i64,
}

/// Whether a user may sign in with their password, or must first choose another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Confirmed,
    ForceChangePassword,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Confirmed => "CONFIRMED",
            Status::ForceChangePassword => "FORCE_CHANGE_PASSWORD",
        }
    }
}

#[derive(Debug, Clone)]
struct Client {
    /// The pool's resource name.
    pool: String,
    id: String,
    flows: Vec<String>,
    id_validity: i64,
    access_validity: i64,
    refresh_validity: i64,
}

/// A refresh token the pool issued.
#[derive(Debug, Clone)]
struct Refresh {
    client: String,
    username: String,
    issued: i64,
}

#[derive(Debug, Clone)]
struct State {
    /// Where the specification puts the imitation, as the pools' issuers begin.
    origin: String,
    region: String,
    /// By resource name.
    pools: BTreeMap<String, Pool>,
    clients: BTreeMap<String, Client>,
    /// How many tokens the pools have issued, which makes each one's `jti`.
    issued: u64,
    refresh: BTreeMap<String, Refresh>,
    /// The sessions of a `NEW_PASSWORD_REQUIRED` challenge not yet answered: the client and the username.
    sessions: BTreeMap<String, (String, String)>,
    sessions_made: u64,
    /// What the services did to the pools since the framework last asked.
    observed: Vec<Observed>,
}

/// The seeds of a pool's keys.
fn id_key(pool: &str) -> &'static jwt::Key {
    jwt::key(&format!("pool:{pool}:id"))
}

fn access_key(pool: &str) -> &'static jwt::Key {
    jwt::key(&format!("pool:{pool}:access"))
}

impl State {
    fn issuer(&self, pool_id: &str) -> String {
        format!("{}/{pool_id}", self.origin)
    }

    /// Another pool in the same region, which the specification does not declare, whose keys are served at
    /// its issuer as any pool's are: who issues the tokens `forge` makes another pool's.
    fn other_pool(&self, pool_id: &str) -> String {
        let mut n = 0;
        loop {
            let id = format!(
                "{}_{}",
                self.region,
                jwt::digest_hex(&format!("other:{pool_id}:{n}"), 9).to_ascii_uppercase()
            );
            if !self.pools.values().any(|p| p.id == id) {
                return id;
            }
            n += 1;
        }
    }

    /// Adds a user to pool `pool`, with a `sub` made from how many users the pool has had.
    #[allow(clippy::too_many_arguments)]
    fn add_user(
        &mut self,
        pool: &str,
        username: String,
        password: Option<String>,
        status: Status,
        attributes: BTreeMap<String, String>,
        groups: Vec<String>,
        now: i64,
    ) -> User {
        let p = self.pools.get_mut(pool).expect("a pool");
        p.created += 1;
        let user = User {
            username,
            sub: jwt::uuid(&format!("sub:{}:{}", p.id, p.created - 1)),
            password,
            status,
            attributes,
            groups,
            enabled: true,
            signed_out: None,
            created: now,
            modified: now,
        };
        p.users.push(user.clone());
        user
    }

    fn jti(&mut self, pool_id: &str) -> String {
        self.issued += 1;
        jwt::uuid(&format!("jti:{pool_id}:{}", self.issued))
    }

    /// An ID token, an access token and a refresh token for `user` of `client`'s pool, issued at `now`.
    fn issue(&mut self, client: &str, username: &str, now: i64) -> (String, String, String) {
        let c = self.clients[client].clone();
        let pool = self.pools[&c.pool].clone();
        let user = pool
            .users
            .iter()
            .find(|u| u.username == username)
            .expect("a user")
            .clone();
        let iss = self.issuer(&pool.id);
        let at = now.div_euclid(1000);
        let origin = self.jti(&pool.id);
        let mut id = json!({
            "sub": user.sub,
            "iss": iss,
            "cognito:username": user.username,
            "origin_jti": origin,
            "aud": c.id,
            "token_use": "id",
            "auth_time": at,
            "iat": at,
            "exp": at + c.id_validity / 1000,
            "jti": self.jti(&pool.id),
        });
        for (name, value) in &user.attributes {
            id[name] = match name.as_str() {
                "email_verified" | "phone_number_verified" => Json::Bool(value == "true"),
                _ => Json::String(value.clone()),
            };
        }
        let mut access = json!({
            "sub": user.sub,
            "iss": iss,
            "client_id": c.id,
            "origin_jti": origin,
            "token_use": "access",
            "scope": "aws.cognito.signin.user.admin",
            "auth_time": at,
            "iat": at,
            "exp": at + c.access_validity / 1000,
            "jti": self.jti(&pool.id),
            "username": user.username,
        });
        if !user.groups.is_empty() {
            id["cognito:groups"] = json!(user.groups);
            access["cognito:groups"] = json!(user.groups);
        }
        let refresh = format!(
            "pbt-refresh.{}",
            jwt::digest_hex(&format!("refresh:{}:{}", pool.id, self.issued), 48)
        );
        self.refresh.insert(
            refresh.clone(),
            Refresh {
                client: client.to_string(),
                username: user.username.clone(),
                issued: now,
            },
        );
        (
            id_key(&pool.id).sign(&id),
            access_key(&pool.id).sign(&access),
            refresh,
        )
    }

    /// The token, if pool `pool` issued it as it is: one of its keys signed it, and its issuer is the pool's.
    fn issued_by(&self, pool: &str, token: &str) -> Option<(jwt::Token, &'static jwt::Key)> {
        let id = &self.pools.get(pool)?.id;
        let parsed = jwt::Token::parse(token)?;
        let key = [id_key(id), access_key(id)]
            .into_iter()
            .find(|k| parsed.kid() == Some(k.kid.as_str()) && k.verifies(&parsed))?;
        (parsed.claim("iss").and_then(Json::as_str) == Some(&self.issuer(id)))
            .then_some((parsed, key))
    }

    fn create_user(
        &mut self,
        pool: &str,
        args: &[(String, Val)],
        now: i64,
    ) -> Result<Performed, Refusal> {
        let username = arg_text(args, "username").unwrap_or_default();
        if username.is_empty() || username.chars().any(char::is_whitespace) {
            return Err(Refusal::Refused(format!(
                "a username is not empty and has no spaces; {username:?} does"
            )));
        }
        let mut attributes = BTreeMap::new();
        match arg(args, "attributes") {
            None | Some(Val::Null) => {}
            Some(Val::Object(fields)) => {
                for (name, value) in fields {
                    let value = match value {
                        Val::Text(t) => t.clone(),
                        Val::Bool(b) => b.to_string(),
                        Val::Int(n) => n.to_string(),
                        other => {
                            return Err(Refusal::Mistake(format!(
                                "a user's attribute is text; `{name}` is {}",
                                other.to_json()
                            )));
                        }
                    };
                    if name == "sub" {
                        return Err(Refusal::Mistake(
                            "a user's `sub` is the pool's to give, not an attribute to set".into(),
                        ));
                    }
                    attributes.insert(name.clone(), value);
                }
            }
            Some(other) => {
                return Err(Refusal::Mistake(format!(
                    "`attributes` is an object of text, such as {{\"email\": \"ada@example.com\"}}; this is {}",
                    other.to_json()
                )));
            }
        }
        let groups = match arg(args, "groups") {
            None | Some(Val::Null) => Vec::new(),
            Some(Val::List(items)) => items
                .iter()
                .map(|g| match g {
                    Val::Text(t) => Ok(t.clone()),
                    other => Err(Refusal::Mistake(format!(
                        "a group is named by text; {} is not",
                        other.to_json()
                    ))),
                })
                .collect::<Result<_, _>>()?,
            Some(other) => {
                return Err(Refusal::Mistake(format!(
                    "`groups` is a list of names, such as [\"admins\"]; this is {}",
                    other.to_json()
                )));
            }
        };
        if self.pools[pool]
            .users
            .iter()
            .any(|u| u.username == username)
        {
            return Ok(results(vec![
                ("created", Val::Bool(false)),
                ("sub", Val::Null),
            ]));
        }
        // With a permanent password, as `AdminCreateUser` and `AdminSetUserPassword` make one; without one,
        // the user cannot sign in with a password until it is set.
        let password = arg_text(args, "password");
        let status = if password.is_some() {
            Status::Confirmed
        } else {
            Status::ForceChangePassword
        };
        let user = self.add_user(pool, username, password, status, attributes, groups, now);
        Ok(results(vec![
            ("created", Val::Bool(true)),
            ("sub", Val::Text(user.sub)),
        ]))
    }

    fn sign_in(
        &mut self,
        client: &str,
        args: &[(String, Val)],
        now: i64,
    ) -> Result<Performed, Refusal> {
        let c = &self.clients[client];
        if arg(args, "answers").is_some() {
            return Err(Refusal::Mistake(
                "signing in with `answers` is custom authentication, which comes with the pool's triggers (ADR 0049) and is not imitated yet".into(),
            ));
        }
        let Some(password) = arg_text(args, "password") else {
            return Err(Refusal::Mistake(
                "`cognito sign_in` signs in with a `password` or the `answers` to custom challenges"
                    .into(),
            ));
        };
        if !c.flows.iter().any(|f| f == "user_password") {
            return Err(Refusal::Mistake(format!(
                "the client `{client}` does not allow \"user_password\" in its `auth_flows`"
            )));
        }
        let username = arg_text(args, "username").unwrap_or_default();
        let pool = &self.pools[&c.pool];
        let ok = pool.users.iter().any(|u| {
            u.username == username
                && u.enabled
                && u.status == Status::Confirmed
                && u.password.as_deref() == Some(password.as_str())
        });
        if !ok {
            return Ok(not_signed_in());
        }
        let (id, access, refresh) = self.issue(client, &username, now);
        Ok(signed_in(id, access, Val::Text(refresh)))
    }

    fn refresh(
        &mut self,
        client: &str,
        args: &[(String, Val)],
        now: i64,
    ) -> Result<Performed, Refusal> {
        let c = &self.clients[client];
        if !c.flows.iter().any(|f| f == "refresh_token") {
            return Err(Refusal::Mistake(format!(
                "the client `{client}` does not allow \"refresh_token\" in its `auth_flows`"
            )));
        }
        let token = arg_text(args, "token").unwrap_or_default();
        let Some(r) = self.refresh.get(&token).cloned() else {
            return Ok(not_signed_in());
        };
        let pool = &self.pools[&c.pool];
        let user = pool.users.iter().find(|u| u.username == r.username);
        let valid = r.client == client
            && now < r.issued + c.refresh_validity
            && user.is_some_and(|u| u.enabled && u.signed_out.is_none_or(|t| t < r.issued));
        if !valid {
            return Ok(not_signed_in());
        }
        // Cognito gives no new refresh token for a refresh.
        let (id, access, _) = self.issue(client, &r.username, now);
        Ok(signed_in(id, access, Val::Null))
    }

    fn sign_out(
        &mut self,
        pool: &str,
        args: &[(String, Val)],
        now: i64,
    ) -> Result<Performed, Refusal> {
        let token = arg_text(args, "token").unwrap_or_default();
        let Some((parsed, _)) = self.issued_by(pool, &token) else {
            return Err(Refusal::Refused(
                "signing out takes an access token the pool issued".into(),
            ));
        };
        let access = parsed.claim("token_use").and_then(Json::as_str) == Some("access");
        let unexpired = parsed
            .claim("exp")
            .and_then(Json::as_i64)
            .is_some_and(|exp| now.div_euclid(1000) < exp);
        let username = parsed.claim("username").and_then(Json::as_str);
        let user = username.and_then(|name| {
            self.pools
                .get_mut(pool)
                .expect("a pool")
                .users
                .iter_mut()
                .find(|u| u.username == name)
        });
        match user {
            Some(u) if access && unexpired => {
                u.signed_out = Some(now);
                Ok(Performed::default())
            }
            _ => Err(Refusal::Refused(
                "signing out takes an access token the pool issued that has not expired, of a user who exists".into(),
            )),
        }
    }

    fn forge(
        &mut self,
        pool: &str,
        args: &[(String, Val)],
        now: i64,
        c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        let token = arg_text(args, "token").unwrap_or_default();
        let Some((parsed, key)) = self.issued_by(pool, &token) else {
            return Err(Refusal::Mistake(format!(
                "`cognito forge` is given a token the pool `{pool}` issued, as it issued it"
            )));
        };
        let defect = c.choose("defect", DEFECTS.len() as u64 - 1) as usize;
        let claims = parsed.claims.clone();
        let exp = claims["exp"].as_i64().unwrap_or(0);
        let forged = match defect {
            0 => {
                let mut changed = claims.clone();
                changed["exp"] = json!(exp + 24 * 3600);
                parsed.with_claims(&changed)
            }
            1 => jwt::key(&format!("unknown:{}", self.pools[pool].id)).sign(&claims),
            2 => jwt::unsigned(&key.kid, &claims),
            3 => jwt::hmac(&key.kid, &claims, key.public_pem().as_bytes()),
            4 => {
                let other = self.other_pool(&self.pools[pool].id);
                let mut theirs = claims.clone();
                theirs["iss"] = json!(self.issuer(&other));
                let k = if parsed.claim("token_use").and_then(Json::as_str) == Some("access") {
                    access_key(&other)
                } else {
                    id_key(&other)
                };
                k.sign(&theirs)
            }
            _ => {
                // Expired an hour before now, valid for as long as it was.
                let lifetime = exp - claims["iat"].as_i64().unwrap_or(exp);
                let end = now.div_euclid(1000) - 3600;
                let mut expired = claims.clone();
                expired["exp"] = json!(end);
                expired["iat"] = json!(end - lifetime);
                expired["auth_time"] = json!(end - lifetime);
                key.sign(&expired)
            }
        };
        Ok(Performed {
            departures: vec![DEFECTS[defect]],
            results: vec![("token".into(), Val::Text(forged))],
            ..Performed::default()
        })
    }

    /// Whether pool `pool` accepts `token` as one of its tokens of `token_use` (`"id"` unless given, or
    /// `"any"` for either), and its
    /// claims if it does: one of its keys signed it, its issuer is the pool's, it has not expired by `now`,
    /// and it was issued to one of the pool's clients. Nothing about the user is looked up, as an
    /// authorizer looks nothing up.
    fn check(&self, pool: &str, args: &[(String, Val)], now: i64) -> Performed {
        let refused = || {
            results(vec![
                ("accepted", Val::Bool(false)),
                ("claims", Val::Object(BTreeMap::new())),
            ])
        };
        let token = arg_text(args, "token").unwrap_or_default();
        let wanted = arg_text(args, "token_use").unwrap_or_else(|| "id".into());
        let Some((parsed, _)) = self.issued_by(pool, &token) else {
            return refused();
        };
        let claim = |n: &str| parsed.claim(n).cloned().unwrap_or(Json::Null);
        let unexpired = claim("exp")
            .as_i64()
            .is_some_and(|e| e > now.div_euclid(1000));
        // `any` is a JWT authorizer's: an ID token or an access token, by its own `token_use`.
        let token_use = claim("token_use");
        let used = token_use.as_str() == Some(wanted.as_str())
            || (wanted == "any" && matches!(token_use.as_str(), Some("id" | "access")));
        let client = match token_use.as_str() {
            Some("access") => claim("client_id"),
            _ => claim("aud"),
        };
        let ours = self
            .clients
            .values()
            .any(|c| c.pool == pool && client.as_str() == Some(c.id.as_str()));
        if !(unexpired && used && ours) {
            return refused();
        }
        results(vec![
            ("accepted", Val::Bool(true)),
            ("claims", Val::from_json(&parsed.claims)),
        ])
    }

    /// The keys served at an issuer's path, `/<pool id>/.well-known/…`: a declared pool's, or another
    /// pool's that `forge` signs with.
    fn served_pool(&self, id: &str) -> bool {
        self.pools
            .values()
            .any(|p| p.id == id || self.other_pool(&p.id) == id)
    }
}

fn arg<'a>(args: &'a [(String, Val)], name: &str) -> Option<&'a Val> {
    args.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn arg_text(args: &[(String, Val)], name: &str) -> Option<String> {
    match arg(args, name) {
        Some(Val::Text(t)) => Some(t.clone()),
        _ => None,
    }
}

fn results(fields: Vec<(&str, Val)>) -> Performed {
    Performed {
        results: fields
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect(),
        ..Performed::default()
    }
}

fn signed_in(id: String, access: String, refresh: Val) -> Performed {
    results(vec![
        ("signed_in", Val::Bool(true)),
        ("id_token", Val::Text(id)),
        ("access_token", Val::Text(access)),
        ("refresh_token", refresh),
        ("challenges", Val::List(Vec::new())),
    ])
}

fn not_signed_in() -> Performed {
    results(vec![
        ("signed_in", Val::Bool(false)),
        ("id_token", Val::Null),
        ("access_token", Val::Null),
        ("refresh_token", Val::Null),
        ("challenges", Val::List(Vec::new())),
    ])
}

fn answer(status: u16, body: &Json) -> Answer {
    Answer {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.to_string().into_bytes(),
    }
}

impl Instance for State {
    fn clone_box(&self) -> Box<dyn Instance> {
        Box::new(self.clone())
    }

    fn handle(
        &mut self,
        now: i64,
        _id: RequestId,
        _host: &str,
        request: &Request,
        _c: &mut dyn Chooser,
    ) -> Handled {
        let path = request.path.split('?').next().unwrap_or_default();
        let well_known = path
            .strip_prefix('/')
            .and_then(|p| p.split_once("/.well-known/"));
        if request.method == "GET"
            && let Some((pool, file)) = well_known
            && self.served_pool(pool)
        {
            let issuer = self.issuer(pool);
            let body = match file {
                "jwks.json" => json!({"keys": [id_key(pool).jwk(), access_key(pool).jwk()]}),
                "openid-configuration" => json!({
                    "issuer": issuer,
                    "jwks_uri": format!("{issuer}/.well-known/jwks.json"),
                    "id_token_signing_alg_values_supported": ["RS256"],
                    "response_types_supported": ["code", "token"],
                    "subject_types_supported": ["public"],
                    "scopes_supported": ["openid", "email", "phone", "profile"],
                    "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
                }),
                _ => {
                    return Handled::Answer {
                        answer: answer(404, &json!({"message": "Not Found"})),
                        poll: false,
                    };
                }
            };
            return Handled::Answer {
                answer: answer(200, &body),
                poll: false,
            };
        }
        if let Some(op) = request
            .header("X-Amz-Target")
            .and_then(|t| t.strip_prefix("AWSCognitoIdentityProviderService."))
        {
            let params: Json = if request.body.is_empty() {
                json!({})
            } else {
                match serde_json::from_slice(&request.body) {
                    Ok(p) => p,
                    Err(_) => {
                        return Handled::Answer {
                            answer: answer(
                                400,
                                &json!({"__type": "SerializationException", "message": "the request body is not JSON"}),
                            ),
                            poll: false,
                        };
                    }
                }
            };
            return self.api(now, op, &params);
        }
        if request.method == "GET" && well_known.is_some() {
            return Handled::Answer {
                answer: answer(404, &json!({"message": "User pool does not exist"})),
                poll: false,
            };
        }
        Handled::Unsupported(format!(
            "{} {}, which is neither a pool's keys nor Cognito's API",
            request.method, request.path
        ))
    }

    fn abandon(&mut self, _id: RequestId) {}

    fn ready(&self, _operation: &str, _resource: &str) -> bool {
        false
    }

    fn perform(
        &mut self,
        now: i64,
        operation: &str,
        resource: &str,
        args: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        let kind = if self.pools.contains_key(resource) {
            "user_pool"
        } else if self.clients.contains_key(resource) {
            "client"
        } else {
            return Err(Refusal::Mistake(format!(
                "`{resource}` is neither a user pool nor a client"
            )));
        };
        let wants = match operation {
            "create_user" | "sign_out" | "forge" | "check" => "user_pool",
            "sign_in" | "refresh" => "client",
            other => {
                return Err(Refusal::Mistake(format!(
                    "Cognito has no operation `{other}`"
                )));
            }
        };
        if kind != wants {
            let example = match wants {
                "user_pool" => "a user pool, such as `cognito.users`",
                _ => "an app client, such as `cognito.app`",
            };
            return Err(Refusal::Mistake(format!(
                "`cognito {operation}` acts on {example}; `{resource}` is a {}",
                if kind == "client" {
                    "client"
                } else {
                    "user pool"
                }
            )));
        }
        match operation {
            "create_user" => self.create_user(resource, args, now),
            "sign_in" => self.sign_in(resource, args, now),
            "refresh" => self.refresh(resource, args, now),
            "sign_out" => self.sign_out(resource, args, now),
            "check" => Ok(self.check(resource, args, now)),
            _ => self.forge(resource, args, now, c),
        }
    }

    fn results(&self, _operation: &str, _delivered: &Val) -> Vec<(String, Val)> {
        Vec::new()
    }

    fn advance(&mut self, _now: i64, _c: &mut dyn Chooser) -> Vec<(RequestId, Answer)> {
        Vec::new()
    }

    fn next_deadline(&self) -> Option<i64> {
        None
    }

    fn idle(&self) -> bool {
        true
    }

    fn read(&self, resource: &str) -> Val {
        let Some(pool) = self.pools.get(resource) else {
            return Val::List(Vec::new());
        };
        Val::List(
            pool.users
                .iter()
                .map(|u| {
                    Val::Object(BTreeMap::from([
                        ("username".into(), Val::Text(u.username.clone())),
                        ("sub".into(), Val::Text(u.sub.clone())),
                        (
                            "attributes".into(),
                            Val::Object(
                                u.attributes
                                    .iter()
                                    .map(|(k, v)| (k.clone(), Val::Text(v.clone())))
                                    .collect(),
                            ),
                        ),
                        (
                            "groups".into(),
                            Val::List(u.groups.iter().cloned().map(Val::Text).collect()),
                        ),
                        ("enabled".into(), Val::Bool(u.enabled)),
                    ]))
                })
                .collect(),
        )
    }

    fn observations(&mut self) -> Vec<Observed> {
        std::mem::take(&mut self.observed)
    }
}

#[cfg(test)]
mod tests;
