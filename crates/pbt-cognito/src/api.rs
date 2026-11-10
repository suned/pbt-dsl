//! Cognito's API, as services call it: AWS JSON 1.1, `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<operation>`, with any credentials (ADR 0049). Only the operations
//! sign-in and user management use are imitated; the calls that change a pool are observed.

use std::collections::BTreeMap;

use pbt_imitation::{Answer, Handled, Observed, Val};
use serde_json::{Value as Json, json};

use crate::{State, Status, User, access_key, jwt};

/// An error as Cognito answers it.
pub(crate) struct Failure {
    code: &'static str,
    message: String,
}

fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
    }
}

fn invalid(message: impl Into<String>) -> Failure {
    fail("InvalidParameterException", message)
}

fn not_authorized(message: impl Into<String>) -> Failure {
    fail("NotAuthorizedException", message)
}

fn answer(status: u16, body: &Json) -> Answer {
    Answer {
        status,
        headers: vec![("Content-Type".into(), "application/x-amz-json-1.1".into())],
        body: body.to_string().into_bytes(),
    }
}

fn failure_answer(f: &Failure) -> Answer {
    let mut a = answer(400, &json!({"__type": f.code, "message": f.message}));
    a.headers
        .push(("x-amzn-ErrorType".into(), format!("{}:", f.code)));
    a
}

fn text<'a>(params: &'a Json, name: &str) -> Result<&'a str, Failure> {
    params
        .get(name)
        .and_then(Json::as_str)
        .ok_or_else(|| invalid(format!("1 validation error detected: Value at '{}' failed to satisfy constraint: Member must not be null", lower_first(name))))
}

fn lower_first(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_lowercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// `[{"Name": …, "Value": …}]`, as Cognito lists attributes.
fn attributes_of(params: &Json, name: &str) -> Result<BTreeMap<String, String>, Failure> {
    let mut out = BTreeMap::new();
    let Some(list) = params.get(name) else {
        return Ok(out);
    };
    for a in list
        .as_array()
        .ok_or_else(|| invalid(format!("{name} is a list")))?
    {
        let n = a
            .get("Name")
            .and_then(Json::as_str)
            .ok_or_else(|| invalid("an attribute has a Name"))?;
        let v = a.get("Value").and_then(Json::as_str).unwrap_or_default();
        if n == "sub" {
            return Err(invalid("Cannot modify an immutable attribute: sub"));
        }
        out.insert(n.to_string(), v.to_string());
    }
    Ok(out)
}

fn listed(user: &User) -> Json {
    let mut list = vec![json!({"Name": "sub", "Value": user.sub})];
    list.extend(
        user.attributes
            .iter()
            .map(|(n, v)| json!({"Name": n, "Value": v})),
    );
    Json::Array(list)
}

fn seconds(ms: i64) -> Json {
    json!(ms as f64 / 1000.0)
}

fn attributes_val(attributes: &BTreeMap<String, String>) -> Val {
    Val::Object(
        attributes
            .iter()
            .map(|(k, v)| (k.clone(), Val::Text(v.clone())))
            .collect(),
    )
}

impl State {
    /// A call to Cognito's API.
    pub(crate) fn api(&mut self, now: i64, operation: &str, params: &Json) -> Handled {
        let result = match operation {
            "AdminCreateUser" => self.admin_create_user(now, params),
            "AdminGetUser" => self.admin_get_user(params),
            "AdminUpdateUserAttributes" => self.admin_update_user_attributes(now, params),
            "AdminDeleteUser" => self.admin_delete_user(params),
            "AdminSetUserPassword" => self.admin_set_user_password(now, params),
            "AdminAddUserToGroup" => self.admin_add_user_to_group(now, params),
            "AdminUserGlobalSignOut" => self.admin_user_global_sign_out(now, params),
            "InitiateAuth" => self.initiate_auth(now, params, false),
            "AdminInitiateAuth" => self.initiate_auth(now, params, true),
            "RespondToAuthChallenge" => self.respond_to_auth_challenge(now, params, false),
            "AdminRespondToAuthChallenge" => self.respond_to_auth_challenge(now, params, true),
            "GetUser" => self.get_user(now, params),
            "GlobalSignOut" => self.global_sign_out(now, params),
            "RevokeToken" => self.revoke_token(params),
            other => {
                return Handled::Unsupported(format!(
                    "Cognito's `{other}`, which is outside the operations sign-in and user management use (ADR 0049)"
                ));
            }
        };
        match result {
            Ok(Reply::Body(body)) => Handled::Answer {
                answer: answer(200, &body),
                poll: false,
            },
            Ok(Reply::Unsupported(what)) => Handled::Unsupported(what),
            Err(f) => Handled::Answer {
                answer: failure_answer(&f),
                poll: false,
            },
        }
    }

    /// The resource name of the pool with id `id`.
    fn pool_named(&self, params: &Json) -> Result<String, Failure> {
        let id = text(params, "UserPoolId")?;
        self.pools
            .iter()
            .find(|(_, p)| p.id == id)
            .map(|(name, _)| name.clone())
            .ok_or_else(|| {
                fail(
                    "ResourceNotFoundException",
                    format!("User pool {id} does not exist."),
                )
            })
    }

    /// The resource name of the client with id `ClientId`.
    fn client_named(&self, params: &Json) -> Result<String, Failure> {
        let id = text(params, "ClientId")?;
        self.clients
            .iter()
            .find(|(_, c)| c.id == id)
            .map(|(name, _)| name.clone())
            .ok_or_else(|| {
                fail(
                    "ResourceNotFoundException",
                    format!("User pool client {id} does not exist."),
                )
            })
    }

    /// The index of the user `Username` names in `pool`, by username or by `sub`, as Cognito finds one.
    fn user_at(&self, pool: &str, username: &str) -> Result<usize, Failure> {
        self.pools[pool]
            .users
            .iter()
            .position(|u| u.username == username || u.sub == username)
            .ok_or_else(|| fail("UserNotFoundException", "User does not exist."))
    }

    fn observe(&mut self, name: &'static str, pool: &str, fields: Vec<(&str, Val)>) {
        self.observed.push(Observed {
            name,
            resource: pool.to_string(),
            fields: fields
                .into_iter()
                .map(|(n, v)| (n.to_string(), v))
                .collect(),
        });
    }

    fn admin_create_user(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let username = text(params, "Username")?.to_string();
        if username.is_empty() || username.chars().any(char::is_whitespace) {
            return Err(invalid(
                "1 validation error detected: Value at 'username' failed to satisfy constraint: Member must satisfy regular expression pattern: [\\p{L}\\p{M}\\p{S}\\p{N}\\p{P}]+",
            ));
        }
        let attributes = attributes_of(params, "UserAttributes")?;
        if self.pools[&pool]
            .users
            .iter()
            .any(|u| u.username == username)
        {
            return Err(fail(
                "UsernameExistsException",
                "User account already exists",
            ));
        }
        let temporary = params
            .get("TemporaryPassword")
            .and_then(Json::as_str)
            .map(String::from)
            .unwrap_or_else(|| {
                format!(
                    "Tmp-{}",
                    jwt::digest_hex(&format!("temporary:{pool}:{username}"), 12)
                )
            });
        let user = self.add_user(
            &pool,
            username.clone(),
            Some(temporary),
            Status::ForceChangePassword,
            attributes.clone(),
            Vec::new(),
            now,
        );
        let body = json!({"User": {
            "Username": user.username,
            "Attributes": listed(&user),
            "UserCreateDate": seconds(now),
            "UserLastModifiedDate": seconds(now),
            "Enabled": true,
            "UserStatus": Status::ForceChangePassword.name(),
        }});
        self.observe(
            "create_user",
            &pool,
            vec![
                ("username", Val::Text(username)),
                ("attributes", attributes_val(&attributes)),
                ("groups", Val::List(Vec::new())),
            ],
        );
        Ok(Reply::Body(body))
    }

    fn admin_get_user(&mut self, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let at = self.user_at(&pool, text(params, "Username")?)?;
        let u = &self.pools[&pool].users[at];
        Ok(Reply::Body(json!({
            "Username": u.username,
            "UserAttributes": listed(u),
            "UserCreateDate": seconds(u.created),
            "UserLastModifiedDate": seconds(u.modified),
            "Enabled": u.enabled,
            "UserStatus": u.status.name(),
        })))
    }

    fn admin_update_user_attributes(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let at = self.user_at(&pool, text(params, "Username")?)?;
        let changed = attributes_of(params, "UserAttributes")?;
        let u = &mut self.pools.get_mut(&pool).expect("a pool").users[at];
        u.attributes.extend(changed.clone());
        u.modified = now;
        let username = u.username.clone();
        self.observe(
            "update_user",
            &pool,
            vec![
                ("username", Val::Text(username)),
                ("attributes", attributes_val(&changed)),
            ],
        );
        Ok(Reply::Body(json!({})))
    }

    fn admin_delete_user(&mut self, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let at = self.user_at(&pool, text(params, "Username")?)?;
        let user = self.pools.get_mut(&pool).expect("a pool").users.remove(at);
        self.refresh.retain(|_, r| r.username != user.username);
        self.observe(
            "delete_user",
            &pool,
            vec![("username", Val::Text(user.username))],
        );
        Ok(Reply::Body(json!({})))
    }

    fn admin_set_user_password(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let at = self.user_at(&pool, text(params, "Username")?)?;
        let password = text(params, "Password")?.to_string();
        let permanent = params
            .get("Permanent")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let u = &mut self.pools.get_mut(&pool).expect("a pool").users[at];
        u.password = Some(password);
        u.status = if permanent {
            Status::Confirmed
        } else {
            Status::ForceChangePassword
        };
        u.modified = now;
        Ok(Reply::Body(json!({})))
    }

    fn admin_add_user_to_group(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let at = self.user_at(&pool, text(params, "Username")?)?;
        let group = text(params, "GroupName")?.to_string();
        let u = &mut self.pools.get_mut(&pool).expect("a pool").users[at];
        if !u.groups.contains(&group) {
            u.groups.push(group);
        }
        u.modified = now;
        Ok(Reply::Body(json!({})))
    }

    fn admin_user_global_sign_out(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let pool = self.pool_named(params)?;
        let at = self.user_at(&pool, text(params, "Username")?)?;
        let u = &mut self.pools.get_mut(&pool).expect("a pool").users[at];
        u.signed_out = Some(now);
        let username = u.username.clone();
        self.observe("sign_out", &pool, vec![("username", Val::Text(username))]);
        Ok(Reply::Body(json!({})))
    }

    /// `InitiateAuth`, or with `admin` `AdminInitiateAuth`: a password, or a refresh token.
    fn initiate_auth(&mut self, now: i64, params: &Json, admin: bool) -> Result<Reply, Failure> {
        let client = self.client_named(params)?;
        if admin && self.pool_named(params)? != self.clients[&client].pool {
            return Err(invalid("The client does not belong to the user pool."));
        }
        let flow = text(params, "AuthFlow")?;
        let empty = json!({});
        let auth = params.get("AuthParameters").unwrap_or(&empty);
        let allows = |f: &str| self.clients[&client].flows.iter().any(|x| x == f);
        match flow {
            // Each password flow is allowed on its own (ADR 0050).
            "USER_PASSWORD_AUTH" | "ADMIN_USER_PASSWORD_AUTH" | "ADMIN_NO_SRP_AUTH"
                if (flow == "USER_PASSWORD_AUTH") != admin =>
            {
                let needs = if admin {
                    "admin_user_password"
                } else {
                    "user_password"
                };
                if !allows(needs) {
                    return Err(invalid(format!("{flow} flow not enabled for this client")));
                }
                let username = text(auth, "USERNAME")?.to_string();
                let password = text(auth, "PASSWORD")?.to_string();
                self.password_auth(now, &client, &username, &password)
            }
            "REFRESH_TOKEN_AUTH" | "REFRESH_TOKEN" => {
                if !allows("refresh_token") {
                    return Err(invalid(format!("{flow} flow not enabled for this client")));
                }
                let token = text(auth, "REFRESH_TOKEN")?;
                let r = self
                    .refresh
                    .get(token)
                    .cloned()
                    .filter(|r| r.client == client)
                    .ok_or_else(|| not_authorized("Invalid Refresh Token"))?;
                let c = &self.clients[&client];
                let pool = &self.pools[&c.pool];
                let user = pool
                    .users
                    .iter()
                    .find(|u| u.username == r.username)
                    .ok_or_else(|| not_authorized("Invalid Refresh Token"))?;
                if now >= r.issued + c.refresh_validity {
                    return Err(not_authorized("Refresh Token has expired"));
                }
                if user.signed_out.is_some_and(|t| t >= r.issued) {
                    return Err(not_authorized("Refresh Token has been revoked"));
                }
                if !user.enabled {
                    return Err(not_authorized("User is disabled."));
                }
                let (id, access, _) = self.issue(&client, &r.username, now);
                Ok(Reply::Body(self.authenticated(&client, id, access, None)))
            }
            "CUSTOM_AUTH" => Ok(Reply::Unsupported(
                "custom authentication, which comes with the pool's triggers (ADR 0049) and is not imitated yet".into(),
            )),
            "USER_SRP_AUTH" | "USER_AUTH" => Ok(Reply::Unsupported(format!(
                "the {flow} flow, which ADR 0049 leaves out"
            ))),
            other => Err(invalid(format!("Unsupported AuthFlow: {other}"))),
        }
    }

    fn password_auth(
        &mut self,
        now: i64,
        client: &str,
        username: &str,
        password: &str,
    ) -> Result<Reply, Failure> {
        let pool = self.clients[client].pool.clone();
        let wrong = || not_authorized("Incorrect username or password.");
        let at = self.user_at(&pool, username).map_err(|_| wrong())?;
        let u = &self.pools[&pool].users[at];
        if u.password.as_deref() != Some(password) {
            return Err(wrong());
        }
        if !u.enabled {
            return Err(not_authorized("User is disabled."));
        }
        let username = u.username.clone();
        if u.status == Status::ForceChangePassword {
            self.sessions_made += 1;
            let session = format!(
                "pbt-session.{}",
                jwt::digest_hex(&format!("session:{pool}:{}", self.sessions_made), 48)
            );
            self.sessions
                .insert(session.clone(), (client.to_string(), username.clone()));
            return Ok(Reply::Body(json!({
                "ChallengeName": "NEW_PASSWORD_REQUIRED",
                "Session": session,
                "ChallengeParameters": {
                    "USER_ID_FOR_SRP": username,
                    "requiredAttributes": "[]",
                    "userAttributes": "{}",
                },
            })));
        }
        let (id, access, refresh) = self.issue(client, &username, now);
        Ok(Reply::Body(self.authenticated(
            client,
            id,
            access,
            Some(refresh),
        )))
    }

    fn authenticated(
        &self,
        client: &str,
        id: String,
        access: String,
        refresh: Option<String>,
    ) -> Json {
        let mut result = json!({
            "AccessToken": access,
            "ExpiresIn": self.clients[client].access_validity / 1000,
            "IdToken": id,
            "TokenType": "Bearer",
        });
        if let Some(r) = refresh {
            result["RefreshToken"] = json!(r);
        }
        json!({"AuthenticationResult": result, "ChallengeParameters": {}})
    }

    fn respond_to_auth_challenge(
        &mut self,
        now: i64,
        params: &Json,
        admin: bool,
    ) -> Result<Reply, Failure> {
        let client = self.client_named(params)?;
        if admin && self.pool_named(params)? != self.clients[&client].pool {
            return Err(invalid("The client does not belong to the user pool."));
        }
        let challenge = text(params, "ChallengeName")?;
        if challenge == "CUSTOM_CHALLENGE" {
            return Ok(Reply::Unsupported(
                "custom authentication, which comes with the pool's triggers (ADR 0049) and is not imitated yet".into(),
            ));
        }
        if challenge != "NEW_PASSWORD_REQUIRED" {
            return Ok(Reply::Unsupported(format!(
                "the challenge {challenge}, which ADR 0049 leaves out"
            )));
        }
        let session = text(params, "Session")?;
        let Some((for_client, username)) = self.sessions.remove(session) else {
            return Err(not_authorized(
                "Invalid session for the user, session is expired.",
            ));
        };
        if for_client != client {
            return Err(not_authorized("Invalid session for the user."));
        }
        let empty = json!({});
        let responses = params.get("ChallengeResponses").unwrap_or(&empty);
        let new = text(responses, "NEW_PASSWORD")?.to_string();
        let pool = self.clients[&client].pool.clone();
        let at = self.user_at(&pool, &username)?;
        let u = &mut self.pools.get_mut(&pool).expect("a pool").users[at];
        u.password = Some(new);
        u.status = Status::Confirmed;
        u.modified = now;
        let (id, access, refresh) = self.issue(&client, &username, now);
        Ok(Reply::Body(self.authenticated(
            &client,
            id,
            access,
            Some(refresh),
        )))
    }

    /// The pool resource and user index of a valid access token: signed by a pool's access key, issued
    /// by it, not expired, and not signed out since.
    fn access_token(&self, now: i64, params: &Json) -> Result<(String, usize), Failure> {
        let token = text(params, "AccessToken")?;
        let invalid_token = || not_authorized("Invalid Access Token");
        let parsed = jwt::Token::parse(token).ok_or_else(invalid_token)?;
        let (pool, _) = self
            .pools
            .iter()
            .find(|(_, p)| {
                let k = access_key(&p.id);
                parsed.kid() == Some(k.kid.as_str())
                    && parsed.header["alg"] == "RS256"
                    && k.verifies(&parsed)
                    && parsed.claim("iss").and_then(Json::as_str) == Some(&self.issuer(&p.id))
            })
            .ok_or_else(invalid_token)?;
        if parsed.claim("token_use").and_then(Json::as_str) != Some("access") {
            return Err(invalid_token());
        }
        let exp = parsed.claim("exp").and_then(Json::as_i64).unwrap_or(0);
        if now.div_euclid(1000) >= exp {
            return Err(not_authorized("Access Token has expired"));
        }
        let username = parsed
            .claim("username")
            .and_then(Json::as_str)
            .unwrap_or_default();
        let at = self.user_at(pool, username)?;
        let iat = parsed.claim("iat").and_then(Json::as_i64).unwrap_or(0);
        let u = &self.pools[pool].users[at];
        if u.signed_out.is_some_and(|t| t.div_euclid(1000) >= iat) {
            return Err(not_authorized("Access Token has been revoked"));
        }
        Ok((pool.clone(), at))
    }

    fn get_user(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let (pool, at) = self.access_token(now, params)?;
        let u = &self.pools[&pool].users[at];
        Ok(Reply::Body(json!({
            "Username": u.username,
            "UserAttributes": listed(u),
        })))
    }

    fn global_sign_out(&mut self, now: i64, params: &Json) -> Result<Reply, Failure> {
        let (pool, at) = self.access_token(now, params)?;
        let u = &mut self.pools.get_mut(&pool).expect("a pool").users[at];
        u.signed_out = Some(now);
        let username = u.username.clone();
        self.observe("sign_out", &pool, vec![("username", Val::Text(username))]);
        Ok(Reply::Body(json!({})))
    }

    fn revoke_token(&mut self, params: &Json) -> Result<Reply, Failure> {
        let client = self.client_named(params)?;
        let token = text(params, "Token")?;
        match self.refresh.get(token) {
            Some(r) if r.client == client => {
                self.refresh.remove(token);
                Ok(Reply::Body(json!({})))
            }
            Some(_) => Err(fail(
                "UnauthorizedException",
                "The token was not issued to this client.",
            )),
            None => Ok(Reply::Body(json!({}))),
        }
    }
}

/// What a call answers: a body, or that it asked for something outside what the imitation implements.
pub(crate) enum Reply {
    Body(Json),
    Unsupported(String),
}
