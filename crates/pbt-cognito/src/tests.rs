use super::*;

const NOW: i64 = 1_893_456_000_000; // 2030-01-01T00:00:00Z

fn resource(kind: &str, name: &str, settings: Vec<(&str, Val)>) -> Resource {
    Resource {
        kind: kind.into(),
        name: name.into(),
        settings: settings
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect(),
    }
}

fn at() -> At {
    At {
        host: "cognito-idp.eu-west-1.amazonaws.com".into(),
        port: 443,
        secure: true,
    }
}

const ISSUER: &str = "https://cognito-idp.eu-west-1.amazonaws.com/eu-west-1_notices";

/// A pool `users` with id `eu-west-1_notices`, and two clients of it, `app` and `admin`.
fn notices() -> Box<dyn Instance> {
    Cognito::new()
        .create(
            &at(),
            &[],
            &[
                resource(
                    "user_pool",
                    "users",
                    vec![("id", Val::Text("eu-west-1_notices".into()))],
                ),
                resource(
                    "client",
                    "app",
                    vec![
                        ("pool", Val::Text("users".into())),
                        ("id", Val::Text("notices-app".into())),
                    ],
                ),
                resource(
                    "client",
                    "admin",
                    vec![
                        ("pool", Val::Text("users".into())),
                        ("id", Val::Text("notices-admin".into())),
                    ],
                ),
            ],
        )
        .unwrap()
}

fn args(fields: &[(&str, Val)]) -> Vec<(String, Val)> {
    fields
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

fn field<'a>(p: &'a Performed, name: &str) -> &'a Val {
    &p.results.iter().find(|(n, _)| n == name).unwrap().1
}

fn token(p: &Performed, name: &str) -> String {
    match field(p, name) {
        Val::Text(t) => t.clone(),
        other => panic!("{name} is {other:?}"),
    }
}

fn create_ada(s: &mut Box<dyn Instance>) -> Performed {
    s.perform(
        NOW,
        "create_user",
        "users",
        &args(&[
            ("username", Val::Text("ada".into())),
            ("password", Val::Text("notices-1".into())),
            (
                "attributes",
                Val::Object(BTreeMap::from([
                    ("email".into(), Val::Text("ada@example.com".into())),
                    ("email_verified".into(), Val::Text("true".into())),
                ])),
            ),
        ]),
        &mut pbt_imitation::WellBehaved,
    )
    .unwrap()
}

fn sign_in(s: &mut Box<dyn Instance>, client: &str, password: &str) -> Performed {
    s.perform(
        NOW,
        "sign_in",
        client,
        &args(&[
            ("username", Val::Text("ada".into())),
            ("password", Val::Text(password.into())),
        ]),
        &mut pbt_imitation::WellBehaved,
    )
    .unwrap()
}

fn get(s: &mut Box<dyn Instance>, path: &str) -> (u16, Json) {
    let request = Request {
        method: "GET".into(),
        path: path.into(),
        headers: Vec::new(),
        body: Vec::new(),
        secure: true,
        entry: None,
        client: pbt_imitation::Client::Service,
    };
    match s.handle(
        NOW,
        0,
        "cognito-idp.eu-west-1.amazonaws.com",
        &request,
        &mut pbt_imitation::WellBehaved,
    ) {
        Handled::Answer { answer, .. } => {
            (answer.status, serde_json::from_slice(&answer.body).unwrap())
        }
        other => panic!("{path}: {other:?}"),
    }
}

/// Whether a verifier that checks everything accepts `token` as an ID token of client `audience`: it takes
/// the key from the issuer it expects, RS256 only, and checks the issuer, the audience and the expiry.
fn accepts(s: &mut Box<dyn Instance>, token: &str, audience: &str, now: i64) -> bool {
    let Some(parsed) = jwt::Token::parse(token) else {
        return false;
    };
    if parsed.header["alg"] != "RS256" {
        return false;
    }
    let (_, jwks) = get(s, "/eu-west-1_notices/.well-known/jwks.json");
    let Some(jwk) = jwks["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| Some(k["kid"].as_str().unwrap()) == parsed.kid())
    else {
        return false;
    };
    let n = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(jwk["n"].as_str().unwrap())
        .unwrap();
    let e = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(jwk["e"].as_str().unwrap())
        .unwrap();
    use base64::Engine;
    use rsa::signature::Verifier;
    let public = rsa::RsaPublicKey::new(
        rsa::BigUint::from_bytes_be(&n),
        rsa::BigUint::from_bytes_be(&e),
    )
    .unwrap();
    let Ok(signature) = rsa::pkcs1v15::Signature::try_from(parsed.signature.as_slice()) else {
        return false;
    };
    let input = format!("{}.{}", parsed.header_part, parsed.claims_part);
    rsa::pkcs1v15::VerifyingKey::<rsa::sha2::Sha256>::new(public)
        .verify(input.as_bytes(), &signature)
        .is_ok()
        && parsed.claims["iss"] == ISSUER
        && parsed.claims["aud"] == audience
        && parsed.claims["token_use"] == "id"
        && parsed.claims["exp"].as_i64().unwrap() > now / 1000
}

/// Chooses `value` at every point.
struct Always(u64);

impl Chooser for Always {
    fn choose(&mut self, _point: &'static str, max: u64) -> u64 {
        self.0.min(max)
    }
}

#[test]
fn a_pool_s_id_is_its_region_s_by_default() {
    let s = Cognito::new()
        .create(&at(), &[], &[resource("user_pool", "users", vec![])])
        .unwrap();
    let mut s = s;
    let (status, config) = get(&mut s, "/eu-west-1_users/.well-known/openid-configuration");
    assert_eq!(status, 200);
    assert_eq!(
        config["issuer"],
        "https://cognito-idp.eu-west-1.amazonaws.com/eu-west-1_users"
    );
}

#[test]
fn a_pool_id_outside_its_region_is_a_mistake() {
    let e = Cognito::new()
        .create(
            &at(),
            &[],
            &[resource(
                "user_pool",
                "users",
                vec![("id", Val::Text("us-east-1_users".into()))],
            )],
        )
        .unwrap_err();
    assert!(e.contains("`<region>_<letters and digits>`"), "{e}");
}

#[test]
fn a_user_is_created_once() {
    let mut s = notices();
    let first = create_ada(&mut s);
    assert_eq!(field(&first, "created"), &Val::Bool(true));
    let sub = field(&first, "sub").clone();
    assert_eq!(create_ada(&mut s).results[0].1, Val::Bool(false));
    assert_eq!(
        field(&create_ada(&mut notices()), "sub"),
        &sub,
        "the same in a replay"
    );
    let Val::List(users) = s.read("users") else {
        panic!()
    };
    assert_eq!(users.len(), 1);
}

#[test]
fn signing_in_issues_tokens_the_pool_s_keys_verify() {
    let mut s = notices();
    create_ada(&mut s);
    let signed = sign_in(&mut s, "app", "notices-1");
    assert_eq!(field(&signed, "signed_in"), &Val::Bool(true));
    let id = token(&signed, "id_token");
    assert!(accepts(&mut s, &id, "notices-app", NOW));
    assert!(!accepts(&mut s, &id, "notices-admin", NOW));
    assert!(!accepts(&mut s, &id, "notices-app", NOW + 2 * HOUR));
    let claims = jwt::Token::parse(&id).unwrap().claims;
    assert_eq!(claims["cognito:username"], "ada");
    assert_eq!(claims["email_verified"], true);
    assert_eq!(claims["email"], "ada@example.com");
    assert_eq!(claims["iat"], NOW / 1000);
    let access = jwt::Token::parse(&token(&signed, "access_token")).unwrap();
    assert_eq!(access.claims["client_id"], "notices-app");
    assert_eq!(access.claims["token_use"], "access");
    assert_ne!(access.kid(), jwt::Token::parse(&id).unwrap().kid());
}

#[test]
fn a_wrong_password_signs_no_one_in() {
    let mut s = notices();
    create_ada(&mut s);
    let refused = sign_in(&mut s, "app", "wrong");
    assert_eq!(field(&refused, "signed_in"), &Val::Bool(false));
    assert_eq!(field(&refused, "id_token"), &Val::Null);
}

#[test]
fn every_forged_token_is_refused_and_named() {
    let mut s = notices();
    create_ada(&mut s);
    let id = token(&sign_in(&mut s, "app", "notices-1"), "id_token");
    let mut seen = Vec::new();
    for defect in 0..DEFECTS.len() as u64 {
        let forged = s
            .perform(
                NOW,
                "forge",
                "users",
                &args(&[("token", Val::Text(id.clone()))]),
                &mut Always(defect),
            )
            .unwrap();
        let bad = token(&forged, "token");
        assert!(
            !accepts(&mut s, &bad, "notices-app", NOW),
            "{:?} was accepted",
            forged.departures
        );
        assert_ne!(bad, id);
        seen.extend(forged.departures);
    }
    assert_eq!(seen, DEFECTS);
}

#[test]
fn another_pool_s_forged_token_verifies_against_its_own_keys() {
    let mut s = notices();
    create_ada(&mut s);
    let id = token(&sign_in(&mut s, "app", "notices-1"), "id_token");
    let forged = s
        .perform(
            NOW,
            "forge",
            "users",
            &args(&[("token", Val::Text(id))]),
            &mut Always(4),
        )
        .unwrap();
    let bad = jwt::Token::parse(&token(&forged, "token")).unwrap();
    let iss = bad.claims["iss"].as_str().unwrap().to_string();
    let other = iss.rsplit('/').next().unwrap();
    assert!(other.starts_with("eu-west-1_") && other != "eu-west-1_notices");
    let (status, jwks) = get(&mut s, &format!("/{other}/.well-known/jwks.json"));
    assert_eq!(status, 200);
    assert!(
        jwks["keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["kid"].as_str() == bad.kid())
    );
}

#[test]
fn forging_needs_a_token_the_pool_issued() {
    let mut s = notices();
    let e = s
        .perform(
            NOW,
            "forge",
            "users",
            &args(&[("token", Val::Text("not.a.token".into()))]),
            &mut pbt_imitation::WellBehaved,
        )
        .unwrap_err();
    assert!(matches!(e, Refusal::Mistake(_)), "{e:?}");
}

#[test]
fn signing_out_stops_refresh_but_not_the_tokens_issued() {
    let mut s = notices();
    create_ada(&mut s);
    let signed = sign_in(&mut s, "app", "notices-1");
    let refresh = token(&signed, "refresh_token");
    let refresh_args = args(&[("token", Val::Text(refresh))]);
    let refreshed = s
        .perform(
            NOW + 1000,
            "refresh",
            "app",
            &refresh_args,
            &mut pbt_imitation::WellBehaved,
        )
        .unwrap();
    assert_eq!(field(&refreshed, "signed_in"), &Val::Bool(true));
    s.perform(
        NOW + 2000,
        "sign_out",
        "users",
        &args(&[("token", Val::Text(token(&signed, "access_token")))]),
        &mut pbt_imitation::WellBehaved,
    )
    .unwrap();
    let after = s
        .perform(
            NOW + 3000,
            "refresh",
            "app",
            &refresh_args,
            &mut pbt_imitation::WellBehaved,
        )
        .unwrap();
    assert_eq!(field(&after, "signed_in"), &Val::Bool(false));
    assert!(accepts(
        &mut s,
        &token(&signed, "id_token"),
        "notices-app",
        NOW + 3000
    ));
}

#[test]
fn an_operation_on_the_wrong_kind_of_resource_is_a_mistake() {
    let mut s = notices();
    let e = s
        .perform(
            NOW,
            "sign_in",
            "users",
            &args(&[
                ("username", Val::Text("ada".into())),
                ("password", Val::Text("p".into())),
            ]),
            &mut pbt_imitation::WellBehaved,
        )
        .unwrap_err();
    assert_eq!(
        e,
        Refusal::Mistake(
            "`cognito sign_in` acts on an app client, such as `cognito.app`; `users` is a user pool"
                .into()
        )
    );
}

/// A call to Cognito's API: the status and the body.
fn call(s: &mut Box<dyn Instance>, now: i64, op: &str, params: Json) -> (u16, Json) {
    let request = Request {
        method: "POST".into(),
        path: "/".into(),
        headers: vec![(
            "X-Amz-Target".into(),
            format!("AWSCognitoIdentityProviderService.{op}"),
        )],
        body: params.to_string().into_bytes(),
        secure: true,
        entry: None,
        client: pbt_imitation::Client::Service,
    };
    match s.handle(
        now,
        0,
        "cognito-idp.eu-west-1.amazonaws.com",
        &request,
        &mut pbt_imitation::WellBehaved,
    ) {
        Handled::Answer { answer, .. } => {
            (answer.status, serde_json::from_slice(&answer.body).unwrap())
        }
        other => panic!("{op}: {other:?}"),
    }
}

#[test]
fn a_user_created_with_a_temporary_password_chooses_another_to_sign_in() {
    let mut s = notices();
    let (status, created) = call(
        &mut s,
        NOW,
        "AdminCreateUser",
        json!({
            "UserPoolId": "eu-west-1_notices",
            "Username": "bob",
            "TemporaryPassword": "Temp-1",
            "MessageAction": "SUPPRESS",
            "UserAttributes": [{"Name": "email", "Value": "bob@example.com"}],
        }),
    );
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["User"]["UserStatus"], "FORCE_CHANGE_PASSWORD");
    assert_eq!(
        s.observations(),
        vec![Observed {
            name: "create_user",
            resource: "users".into(),
            fields: vec![
                ("username".into(), Val::Text("bob".into())),
                (
                    "attributes".into(),
                    Val::Object(BTreeMap::from([(
                        "email".into(),
                        Val::Text("bob@example.com".into())
                    )]))
                ),
                ("groups".into(), Val::List(Vec::new())),
            ],
        }]
    );
    let (_, again) = call(
        &mut s,
        NOW,
        "AdminCreateUser",
        json!({"UserPoolId": "eu-west-1_notices", "Username": "bob"}),
    );
    assert_eq!(again["__type"], "UsernameExistsException");
    let (_, challenge) = call(
        &mut s,
        NOW,
        "InitiateAuth",
        json!({"AuthFlow": "USER_PASSWORD_AUTH", "ClientId": "notices-app",
               "AuthParameters": {"USERNAME": "bob", "PASSWORD": "Temp-1"}}),
    );
    assert_eq!(challenge["ChallengeName"], "NEW_PASSWORD_REQUIRED");
    let (status, answered) = call(
        &mut s,
        NOW,
        "RespondToAuthChallenge",
        json!({"ClientId": "notices-app", "ChallengeName": "NEW_PASSWORD_REQUIRED",
               "Session": challenge["Session"],
               "ChallengeResponses": {"USERNAME": "bob", "NEW_PASSWORD": "Chosen-1"}}),
    );
    assert_eq!(status, 200, "{answered}");
    let id = answered["AuthenticationResult"]["IdToken"]
        .as_str()
        .unwrap();
    assert!(accepts(&mut s, id, "notices-app", NOW));
    let (_, signed) = call(
        &mut s,
        NOW,
        "InitiateAuth",
        json!({"AuthFlow": "USER_PASSWORD_AUTH", "ClientId": "notices-app",
               "AuthParameters": {"USERNAME": "bob", "PASSWORD": "Chosen-1"}}),
    );
    assert!(signed["AuthenticationResult"]["RefreshToken"].is_string());
}

#[test]
fn a_user_is_found_by_username_or_sub_and_changed() {
    let mut s = notices();
    let sub = token(&create_ada(&mut s), "sub");
    let (_, by_sub) = call(
        &mut s,
        NOW,
        "AdminGetUser",
        json!({"UserPoolId": "eu-west-1_notices", "Username": sub}),
    );
    assert_eq!(by_sub["Username"], "ada");
    assert_eq!(by_sub["UserStatus"], "CONFIRMED");
    call(
        &mut s,
        NOW,
        "AdminUpdateUserAttributes",
        json!({"UserPoolId": "eu-west-1_notices", "Username": "ada",
               "UserAttributes": [{"Name": "email_verified", "Value": "false"}]}),
    );
    let (_, after) = call(
        &mut s,
        NOW,
        "AdminGetUser",
        json!({"UserPoolId": "eu-west-1_notices", "Username": "ada"}),
    );
    assert!(
        after["UserAttributes"]
            .as_array()
            .unwrap()
            .contains(&json!({"Name": "email_verified", "Value": "false"}))
    );
    assert_eq!(s.observations()[0].name, "update_user");
    call(
        &mut s,
        NOW,
        "AdminDeleteUser",
        json!({"UserPoolId": "eu-west-1_notices", "Username": "ada"}),
    );
    let (status, gone) = call(
        &mut s,
        NOW,
        "AdminGetUser",
        json!({"UserPoolId": "eu-west-1_notices", "Username": "ada"}),
    );
    assert_eq!(
        (status, gone["__type"].as_str()),
        (400, Some("UserNotFoundException"))
    );
}

#[test]
fn signing_in_fails_as_cognito_s_does() {
    let mut s = notices();
    create_ada(&mut s);
    let (status, wrong) = call(
        &mut s,
        NOW,
        "InitiateAuth",
        json!({"AuthFlow": "USER_PASSWORD_AUTH", "ClientId": "notices-app",
               "AuthParameters": {"USERNAME": "ada", "PASSWORD": "wrong"}}),
    );
    assert_eq!(status, 400);
    assert_eq!(wrong["__type"], "NotAuthorizedException");
    let (_, nobody) = call(
        &mut s,
        NOW,
        "InitiateAuth",
        json!({"AuthFlow": "USER_PASSWORD_AUTH", "ClientId": "notices-app",
               "AuthParameters": {"USERNAME": "eve", "PASSWORD": "x"}}),
    );
    assert_eq!(nobody["__type"], "NotAuthorizedException");
    let (_, refresh) = call(
        &mut s,
        NOW,
        "InitiateAuth",
        json!({"AuthFlow": "REFRESH_TOKEN_AUTH", "ClientId": "notices-app",
               "AuthParameters": {"REFRESH_TOKEN": "x"}}),
    );
    assert_eq!(
        (refresh["__type"].as_str(), refresh["message"].as_str()),
        (
            Some("NotAuthorizedException"),
            Some("Invalid Refresh Token")
        )
    );
    let (_, client) = call(
        &mut s,
        NOW,
        "InitiateAuth",
        json!({"AuthFlow": "USER_PASSWORD_AUTH", "ClientId": "nobody",
               "AuthParameters": {"USERNAME": "ada", "PASSWORD": "notices-1"}}),
    );
    assert_eq!(client["__type"], "ResourceNotFoundException");
}

#[test]
fn a_signed_out_user_s_access_token_is_refused_by_the_api() {
    let mut s = notices();
    create_ada(&mut s);
    let access = token(&sign_in(&mut s, "app", "notices-1"), "access_token");
    let (_, me) = call(&mut s, NOW, "GetUser", json!({"AccessToken": access}));
    assert_eq!(me["Username"], "ada");
    let (status, _) = call(
        &mut s,
        NOW + 1000,
        "GlobalSignOut",
        json!({"AccessToken": access}),
    );
    assert_eq!(status, 200);
    assert_eq!(s.observations()[0].name, "sign_out");
    let (_, revoked) = call(
        &mut s,
        NOW + 2000,
        "GetUser",
        json!({"AccessToken": access}),
    );
    assert_eq!(revoked["message"], "Access Token has been revoked");
    let (_, expired) = call(
        &mut s,
        NOW + 2 * HOUR,
        "GetUser",
        json!({"AccessToken": access}),
    );
    assert_eq!(expired["message"], "Access Token has expired");
}

#[test]
fn what_is_outside_the_api_is_reported() {
    let mut s = notices();
    let request = Request {
        method: "POST".into(),
        path: "/".into(),
        headers: vec![(
            "X-Amz-Target".into(),
            "AWSCognitoIdentityProviderService.ListUsers".into(),
        )],
        body: b"{}".to_vec(),
        secure: true,
        entry: None,
        client: pbt_imitation::Client::Service,
    };
    assert!(matches!(
        s.handle(
            NOW,
            0,
            "cognito-idp.eu-west-1.amazonaws.com",
            &request,
            &mut pbt_imitation::WellBehaved
        ),
        Handled::Unsupported(_)
    ));
}

fn checked(s: &mut Box<dyn Instance>, token: &str, token_use: &str, now: i64) -> Option<Val> {
    let p = s
        .perform(
            now,
            "check",
            "users",
            &args(&[
                ("token", Val::Text(token.into())),
                ("token_use", Val::Text(token_use.into())),
            ]),
            &mut pbt_imitation::WellBehaved,
        )
        .unwrap();
    (field(&p, "accepted") == &Val::Bool(true)).then(|| field(&p, "claims").clone())
}

#[test]
fn a_check_accepts_the_pool_s_own_tokens_with_their_claims_and_no_forged_one() {
    let mut s = notices();
    create_ada(&mut s);
    let signed_in = sign_in(&mut s, "app", "notices-1");
    let id = token(&signed_in, "id_token");
    let Some(Val::Object(claims)) = checked(&mut s, &id, "id", NOW) else {
        panic!("refused")
    };
    assert_eq!(claims["email_verified"], Val::Bool(true));
    assert_eq!(claims["aud"], Val::Text("notices-app".into()));
    // An ID token is not an access token, and an expired one is refused.
    assert_eq!(checked(&mut s, &id, "access", NOW), None);
    assert!(checked(&mut s, &token(&signed_in, "access_token"), "access", NOW).is_some());
    assert_eq!(checked(&mut s, &id, "id", NOW + 2 * HOUR), None);
    assert!(checked(&mut s, &id, "any", NOW).is_some());
    assert!(checked(&mut s, &token(&signed_in, "access_token"), "any", NOW).is_some());
    for defect in 0..DEFECTS.len() as u64 {
        let forged = s
            .perform(
                NOW,
                "forge",
                "users",
                &args(&[("token", Val::Text(id.clone()))]),
                &mut Always(defect),
            )
            .unwrap();
        assert_eq!(
            checked(&mut s, &token(&forged, "token"), "id", NOW),
            None,
            "{:?}",
            forged.departures
        );
    }
}

#[test]
fn each_password_flow_is_allowed_on_its_own() {
    let client = |name: &str, flows: &[&str]| {
        resource(
            "client",
            name,
            vec![
                ("pool", Val::Text("users".into())),
                (
                    "auth_flows",
                    Val::List(flows.iter().map(|f| Val::Text(f.to_string())).collect()),
                ),
            ],
        )
    };
    let mut s = Cognito::new()
        .create(
            &at(),
            &[],
            &[
                resource(
                    "user_pool",
                    "users",
                    vec![("id", Val::Text("eu-west-1_notices".into()))],
                ),
                client("app", &["user_password"]),
                client("backend", &["admin_user_password"]),
            ],
        )
        .unwrap();
    create_ada(&mut s);
    let sign_in = |s: &mut Box<dyn Instance>, op: &str, flow: &str, client: &str| {
        call(
            s,
            NOW,
            op,
            json!({"AuthFlow": flow, "ClientId": client, "UserPoolId": "eu-west-1_notices",
                   "AuthParameters": {"USERNAME": "ada", "PASSWORD": "notices-1"}}),
        )
    };
    let (_, refused) = sign_in(
        &mut s,
        "AdminInitiateAuth",
        "ADMIN_USER_PASSWORD_AUTH",
        "app",
    );
    assert_eq!(
        (refused["__type"].as_str(), refused["message"].as_str()),
        (
            Some("InvalidParameterException"),
            Some("ADMIN_USER_PASSWORD_AUTH flow not enabled for this client")
        )
    );
    assert_eq!(
        sign_in(&mut s, "InitiateAuth", "USER_PASSWORD_AUTH", "backend").0,
        400
    );
    assert_eq!(
        sign_in(&mut s, "InitiateAuth", "USER_PASSWORD_AUTH", "app").0,
        200
    );
    assert_eq!(
        sign_in(&mut s, "AdminInitiateAuth", "ADMIN_NO_SRP_AUTH", "backend").0,
        200
    );
}
