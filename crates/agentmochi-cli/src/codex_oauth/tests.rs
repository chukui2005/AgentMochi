use super::*;
use agentmochi_adapters::{TransportError, TransportRequest, TransportResponse};
use std::{cell::Cell, fs};

pub(crate) const USAGE: &str = r#"{
    "user_id":"user-a","account_id":"work-a",
    "rate_limit":{"primary_window":{"used_percent":35,"limit_window_seconds":18000,"reset_at":5000}},
    "credits":{"has_credits":false,"balance":"0"},
    "other":"RAW_RESPONSE_MARKER"
}"#;

pub(crate) fn login(home: &Path, user: &str, workspace: &str, exp: i64) {
    let claims = serde_json::json!({
        "exp":exp, "iss":"https://auth.openai.com",
        "https://api.openai.com/auth": {"chatgpt_user_id":user, "chatgpt_account_id":workspace}
    });
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let auth = serde_json::json!({
        "auth_mode":"chatgpt", "OPENAI_API_KEY":null,
        "tokens":{"account_id":workspace,"access_token":format!("fiction.{payload}.ACCESS_MARKER"),
                  "refresh_token":"REFRESH_MARKER","id_token":"IGNORED_MARKER"}
    });
    fs::write(home.join("auth.json"), auth.to_string()).unwrap();
}

pub(crate) struct Fake<'a> {
    pub calls: Cell<usize>,
    pub reply: &'a dyn Fn() -> (u16, &'static str),
}

impl<'a> Fake<'a> {
    pub fn new(reply: &'a dyn Fn() -> (u16, &'static str)) -> Self {
        Self {
            calls: Cell::new(0),
            reply,
        }
    }
}

impl Transport for Fake<'_> {
    fn get(&self, req: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.calls.set(self.calls.get() + 1);
        assert_eq!(req.url(), "https://chatgpt.com/backend-api/wham/usage");
        assert!(req.bearer().ends_with(b".ACCESS_MARKER"));
        assert!(!req.raw_authorization());
        let (status, body) = (self.reply)();
        Ok(TransportResponse {
            status,
            body: body.into(),
            retry_after_seconds: (status == 429).then_some(900),
        })
    }
}

#[test]
fn file_login_allows_same_account_rotation_but_not_identity_or_home_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    login(home, "user-a", "work-a", 1800);
    let fake = Fake::new(&|| (200, USAGE));
    let mut reader = Reader {
        transport: &fake,
        home: &|| Some(home.into()),
    };
    let original = fs::read(home.join("auth.json")).unwrap();
    let (read, grant) = reader.read(None, &|| 1000).unwrap();
    assert_eq!(read.status, "ok");
    assert_eq!(read.metrics.len(), 2);
    assert_eq!(fs::read(home.join("auth.json")).unwrap(), original);
    let safe = serde_json::to_string(&(grant, read.metrics)).unwrap();
    for forbidden in ["MARKER", "user-a", "work-a", "access_token", "auth.json"] {
        assert!(!safe.contains(forbidden));
    }
    login(home, "user-a", "work-a", 4000);
    assert!(reader.read(Some(grant), &|| 1900).is_ok());
    for (user, workspace) in [("user-b", "work-a"), ("user-a", "work-b")] {
        login(home, user, workspace, 4000);
        assert_eq!(
            reader.read(Some(grant), &|| 1900).err(),
            Some(Error::Changed)
        );
    }
    let different = || Some(home.join("missing"));
    reader.home = &different;
    assert_eq!(
        reader.read(Some(grant), &|| 1900).err(),
        Some(Error::Changed)
    );
    assert_eq!(fake.calls.get(), 2);
}

#[test]
fn in_flight_login_replacement_and_expired_windows_never_become_successes() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    for (next, expected) in [("user-a", None), ("user-b", Some(Error::Changed))] {
        login(home, "user-a", "work-a", 2000);
        let rotate = || {
            login(home, next, "work-a", 8000);
            (200, USAGE)
        };
        let fake = Fake::new(&rotate);
        let reader = Reader {
            transport: &fake,
            home: &|| Some(home.into()),
        };
        assert_eq!(reader.read(None, &|| 1000).err(), expected);
        assert_eq!(fake.calls.get(), 1);
    }
    login(home, "user-a", "work-a", 8000);
    let fake = Fake::new(&|| (200, USAGE));
    let reader = Reader {
        transport: &fake,
        home: &|| Some(home.into()),
    };
    // Expired windows cannot turn zero add-on credits into an exhaustion alert.
    assert_eq!(reader.read(None, &|| 5000).err(), Some(Error::NoReading));
    assert_eq!(reader.read(None, &|| 8000).err(), Some(Error::Expired));
    assert_eq!(fake.calls.get(), 1);
}

#[test]
fn invalid_authority_or_unidentifiable_login_never_reaches_the_service() {
    let temp = tempfile::tempdir().unwrap();
    let fake = Fake::new(&|| panic!("unexpected request"));
    let reader = Reader {
        transport: &fake,
        home: &|| Some(temp.path().into()),
    };
    for (authority, user, exp) in [
        ("https://other.example", Some("user-a"), "2000"),
        ("https://auth.openai.com", None, "2000"),
        ("https://auth.openai.com", Some("user-a"), "false"),
        ("https://auth.openai.com", Some("user-a"), "1.25"),
    ] {
        let claims = serde_json::json!({
            "iss":authority,"exp":serde_json::from_str::<serde_json::Value>(exp).unwrap(),
            "https://api.openai.com/auth":{"chatgpt_user_id":user, "chatgpt_account_id":"work-a"}
        });
        let data = URL_SAFE_NO_PAD.encode(claims.to_string());
        let file =
            serde_json::json!({"tokens":{"access_token":format!("abc.{data}.ACCESS_MARKER")}});
        fs::write(temp.path().join("auth.json"), file.to_string()).unwrap();
        assert!(reader.read(None, &|| 1000).is_err());
    }
    assert_eq!(fake.calls.get(), 0);
}

#[test]
fn position_arrays_cannot_supply_file_login_or_claims() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let fake = Fake::new(&|| (200, USAGE));
    let reader = Reader {
        transport: &fake,
        home: &|| Some(home.into()),
    };
    login(home, "user-a", "work-a", 3000);
    let path = home.join("auth.json");
    let file: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let tokens = &file["tokens"];
    let top = serde_json::json!([null, null, tokens]);
    let nested = serde_json::json!({"tokens":[tokens["access_token"], "work-a"]});
    let mut inputs = vec![top, nested];
    for claims in [
        serde_json::json!([3000,null,"user-a",{"chatgpt_account_id":"work-a"}]),
        serde_json::json!({"exp":3000,"https://api.openai.com/auth":["work-a","user-a",null,null]}),
    ] {
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        inputs.push(serde_json::json!({"tokens":{"access_token":format!("fiction.{payload}.ACCESS_MARKER")}}));
    }
    for input in inputs {
        fs::write(&path, input.to_string()).unwrap();
        assert_eq!(reader.read(None, &|| 1000).err(), Some(Error::InvalidLogin));
    }
    assert_eq!(fake.calls.get(), 0);
}

#[test]
fn unusable_files_fail_before_transport_and_do_not_leak_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let fake = Fake::new(&|| panic!("unexpected request"));
    let reader = Reader {
        transport: &fake,
        home: &|| Some(home.into()),
    };
    assert_eq!(reader.read(None, &|| 1).err(), Some(Error::Unavailable));
    for input in [
        "not json",
        r#"{"OPENAI_API_KEY":"SECRET"}"#,
        r#"{"tokens":{"access_token":"opaque-SECRET"}}"#,
        r#"{"tokens":{"access_token":"a.b.c","account_id":"a"}}"#,
        &"x".repeat(MAX_LOGIN_BYTES + 1),
    ] {
        fs::write(home.join("auth.json"), input).unwrap();
        assert_eq!(reader.read(None, &|| 1).err(), Some(Error::InvalidLogin));
    }
    login(home, "user-a", "work-a", 3000);
    let file = home.join("auth.json");
    let valid = fs::read_to_string(&file).unwrap();
    for bad in [
        valid.replace("chatgpt", "apikey"),
        valid.replace("work-a", "work-b"),
        valid.replace("null", "\"SECRET\""),
    ] {
        fs::write(&file, bad).unwrap();
        assert!(reader.read(None, &|| 1).is_err());
    }
    let relative = Reader {
        home: &|| Some("relative".into()),
        ..reader
    };
    assert_eq!(relative.read(None, &|| 1).err(), Some(Error::InvalidLogin));
    let parent = Reader {
        home: &|| Some(home.join("bad").join("..")),
        ..reader
    };
    assert_eq!(parent.read(None, &|| 1).err(), Some(Error::InvalidLogin));
    assert_eq!(fake.calls.get(), 0);
}
