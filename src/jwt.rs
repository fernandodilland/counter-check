use crate::{Mismatch, Rule, decimal::Decimal, json::Node};
use std::{
    cmp::Ordering,
    fmt,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// A signature algorithm of [RFC 7518](https://www.rfc-editor.org/rfc/rfc7518) or
/// [RFC 8037](https://www.rfc-editor.org/rfc/rfc8037). `none` is never allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Algorithm {
    HS256,
    HS384,
    HS512,
    RS256,
    RS384,
    RS512,
    PS256,
    PS384,
    PS512,
    ES256,
    ES384,
    ES512,
    EdDSA,
}

impl Algorithm {
    const ALL: [(&'static str, Self); 13] = [
        ("HS256", Self::HS256),
        ("HS384", Self::HS384),
        ("HS512", Self::HS512),
        ("RS256", Self::RS256),
        ("RS384", Self::RS384),
        ("RS512", Self::RS512),
        ("PS256", Self::PS256),
        ("PS384", Self::PS384),
        ("PS512", Self::PS512),
        ("ES256", Self::ES256),
        ("ES384", Self::ES384),
        ("ES512", Self::ES512),
        ("EdDSA", Self::EdDSA),
    ];

    /// Whether a correct signature could look like this one. It needs no key.
    fn could_be(self, signature: &[u8]) -> bool {
        // Neither half of an ECDSA signature can be zero (CVE-2022-21449).
        let halves = |size: usize| {
            signature.len() == size * 2
                && signature
                    .chunks(size)
                    .all(|half| half.iter().any(|b| *b != 0))
        };
        match self {
            Self::HS256 => signature.len() == 32,
            Self::HS384 => signature.len() == 48,
            Self::HS512 => signature.len() == 64,
            // Keys have at least 2048 bits.
            Self::RS256 | Self::RS384 | Self::RS512 | Self::PS256 | Self::PS384 | Self::PS512 => {
                signature.len() >= 256 && signature.iter().any(|b| *b != 0)
            }
            Self::ES256 => halves(32),
            Self::ES384 => halves(48),
            Self::ES512 => halves(66),
            Self::EdDSA => matches!(signature.len(), 64 | 114),
        }
    }
}

/// What a signature is about, for [`Jwt::verify_with`].
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Signed<'a> {
    /// The algorithm that the token declares, which is one of the allowed ones.
    pub algorithm: Algorithm,
    /// The `kid` of the header.
    pub key_id: Option<&'a str>,
    /// The bytes that are signed.
    pub message: &'a [u8],
    /// The signature, already decoded.
    pub signature: &'a [u8],
}

type Verify = Arc<dyn Fn(Signed<'_>) -> bool + Send + Sync>;

/// How to check again a token that the application has already verified.
///
/// The token is decoded by code of this crate, and repeated claims, claims of
/// another type and signatures that are impossible for the algorithm are refused.
///
/// **The signature itself is only verified with [`verify_with`](Self::verify_with).**
/// This crate has no cryptography of its own.
///
/// ```
/// use counter_check::{Algorithm, Jwt};
///
/// let jwt = Jwt::new([Algorithm::RS256])
///     .issuer("https://auth.example.com")
///     .audience("api");
/// assert!(jwt.check("not.a.token").is_err());
/// ```
#[derive(Clone)]
pub struct Jwt {
    algorithms: Vec<Algorithm>,
    issuer: Option<String>,
    audience: Option<String>,
    leeway: Duration,
    expiry: bool,
    verify: Option<Verify>,
}

impl fmt::Debug for Jwt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Jwt")
            .field("algorithms", &self.algorithms)
            .field("issuer", &self.issuer)
            .field("audience", &self.audience)
            .field("leeway", &self.leeway)
            .field("expiry", &self.expiry)
            .field("verifies_signatures", &self.verify.is_some())
            .finish()
    }
}

/// Any [`Algorithm`], issuer and audience.
impl Default for Jwt {
    fn default() -> Self {
        Self::new(Algorithm::ALL.map(|(_, algorithm)| algorithm))
    }
}

impl Jwt {
    /// Allows only these algorithms. Tokens must have an `exp` claim.
    #[must_use]
    pub fn new(algorithms: impl IntoIterator<Item = Algorithm>) -> Self {
        Self {
            algorithms: algorithms.into_iter().collect(),
            issuer: None,
            audience: None,
            leeway: Duration::from_secs(65),
            expiry: true,
            verify: None,
        }
    }

    /// The value that the `iss` claim must have.
    #[must_use]
    pub fn issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    /// The value that the `aud` claim must have or contain.
    #[must_use]
    pub fn audience(mut self, audience: impl Into<String>) -> Self {
        self.audience = Some(audience.into());
        self
    }

    /// The tolerance for `exp` and `nbf`. It should be a little more than that of the
    /// first check, because this one happens at another moment.
    ///
    /// By default it is 65 seconds, as the usual tolerance is 60.
    #[must_use]
    pub fn leeway(mut self, leeway: Duration) -> Self {
        self.leeway = leeway;
        self
    }

    /// Accepts tokens without an `exp` claim. If there is one, it is still checked.
    #[must_use]
    pub fn optional_expiry(mut self) -> Self {
        self.expiry = false;
        self
    }

    /// Verifies the signature too, with a function that returns whether it is correct.
    ///
    /// Use a cryptographic library **other than** the one of the first check. With the
    /// same one, a vulnerability in it would affect both.
    #[must_use]
    pub fn verify_with(
        mut self,
        verify: impl Fn(Signed<'_>) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.verify = Some(Arc::new(verify));
        self
    }

    /// Checks a token, without the word `Bearer`.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with the token.
    pub fn check(&self, token: &str) -> Result<(), Mismatch> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        self.check_at(token, now.map_or(0, |now| now.as_secs()))
    }

    fn check_at(&self, token: &str, now: u64) -> Result<(), Mismatch> {
        let wrong = |rule| Mismatch::new("token", rule);
        let (message, signature) = token.rsplit_once('.').ok_or(wrong(Rule::Syntax))?;
        let (header, claims) = message.split_once('.').ok_or(wrong(Rule::Syntax))?;
        let signature = base64url(signature).ok_or(wrong(Rule::Syntax))?;
        let header = read(header).map_err(|rule| Mismatch::new("token header", rule))?;
        let claims = read(claims).map_err(|rule| Mismatch::new("token claims", rule))?;

        let name = header.get("alg").and_then(Node::text);
        let algorithm = Algorithm::ALL
            .iter()
            .find(|(known, _)| Some(*known) == name)
            .map(|(_, algorithm)| *algorithm)
            .filter(|algorithm| self.algorithms.contains(algorithm))
            .ok_or(wrong(Rule::Algorithm))?;
        // Extensions that must be understood, and that are not.
        if header.get("crit").is_some() {
            return Err(Mismatch::new("token crit", Rule::Unexpected));
        }
        if !algorithm.could_be(&signature) {
            return Err(wrong(Rule::Signature));
        }
        self.check_claims(&claims, now)?;
        let signed = Signed {
            algorithm,
            key_id: header.get("kid").and_then(Node::text),
            message: message.as_bytes(),
            signature: &signature,
        };
        match &self.verify {
            Some(verify) if !verify(signed) => Err(wrong(Rule::Signature)),
            _ => Ok(()),
        }
    }

    fn check_claims(&self, claims: &Node, now: u64) -> Result<(), Mismatch> {
        let early = now.saturating_sub(self.leeway.as_secs()).to_string();
        let late = now.saturating_add(self.leeway.as_secs()).to_string();
        // The claim, whether it has to exist, and what it cannot be.
        let times = [
            ("exp", self.expiry, &early, Ordering::Less, Rule::Expired),
            ("nbf", false, &late, Ordering::Greater, Rule::NotYetValid),
        ];
        for (name, required, limit, wrong, rule) in times {
            let place = || format!("token {name}");
            let Some(claim) = claims.get(name) else {
                if required {
                    return Err(Mismatch::new(place(), Rule::Missing));
                }
                continue;
            };
            let time = claim.number().and_then(Decimal::parse);
            let time = time.ok_or_else(|| Mismatch::new(place(), Rule::Type))?;
            if Decimal::parse(limit).is_some_and(|limit| time.compare(limit) == wrong) {
                return Err(Mismatch::new(place(), rule));
            }
        }
        for (name, expected) in [("iss", &self.issuer), ("aud", &self.audience)] {
            let Some(expected) = expected else {
                continue;
            };
            let is = |node: &Node| node.text() == Some(expected);
            let rule = match claims.get(name) {
                None => Rule::Missing,
                Some(claim) if is(claim) => continue,
                Some(claim) if name == "aud" && claim.items().iter().any(is) => continue,
                Some(_) => Rule::Value,
            };
            return Err(Mismatch::new(format!("token {name}"), rule));
        }
        Ok(())
    }
}

/// Decodes an object of the token. Repeated names are an error.
fn read(part: &str) -> Result<Node, Rule> {
    let bytes = base64url(part).ok_or(Rule::Syntax)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Rule::Syntax)?;
    match Node::parse(text)? {
        node @ Node::Object(_) => Ok(node),
        _ => Err(Rule::Type),
    }
}

/// Base64url without padding, and with a single way to write each value.
fn base64url(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0_u32, 0);
    for byte in text.bytes() {
        let six = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        buffer = buffer << 6 | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push(u8::try_from(buffer >> bits).ok()?);
            buffer &= (1 << bits) - 1;
        }
    }
    (bits < 6 && buffer == 0).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::prelude::*;
    use proptest::prelude::*;

    const NOW: u64 = 1_800_000_000;

    fn token(header: &str, claims: &str, signature: &[u8]) -> String {
        let [h, c, s] = [header.as_bytes(), claims.as_bytes(), signature]
            .map(|part| BASE64_URL_SAFE_NO_PAD.encode(part));
        format!("{h}.{c}.{s}")
    }

    fn claims(jwt: &Jwt, claims: &str) -> Result<(), (String, Rule)> {
        jwt.check_at(&token(r#"{"alg":"HS256"}"#, claims, &[7; 32]), NOW)
            .map_err(|m| (m.place().to_owned(), m.rule()))
    }

    #[test]
    fn times() {
        let jwt = Jwt::new([Algorithm::HS256]);
        for good in [
            r#"{"exp":1800000000}"#,
            r#"{"exp":1799999935}"#,
            r#"{"exp":1.8e9,"nbf":1800000065}"#,
            r#"{"exp":99999999999999999999999}"#,
        ] {
            assert_eq!(claims(&jwt, good), Ok(()), "{good}");
        }
        for (bad, place, rule) in [
            (r#"{"exp":1799999934}"#, "token exp", Rule::Expired),
            (r#"{"exp":-1}"#, "token exp", Rule::Expired),
            (r#"{"exp":"1800000000"}"#, "token exp", Rule::Type),
            (r#"{"exp":null}"#, "token exp", Rule::Type),
            ("{}", "token exp", Rule::Missing),
            (
                r#"{"exp":1900000000,"nbf":1800000066}"#,
                "token nbf",
                Rule::NotYetValid,
            ),
            (
                r#"{"exp":1900000000,"nbf":"99999999999"}"#,
                "token nbf",
                Rule::Type,
            ),
            (
                r#"{"exp":1,"exp":1900000000}"#,
                "token claims",
                Rule::Duplicate,
            ),
            (
                r#"{"exp":1,"\u0065xp":1900000000}"#,
                "token claims",
                Rule::Duplicate,
            ),
            ("[]", "token claims", Rule::Type),
        ] {
            assert_eq!(claims(&jwt, bad), Err((place.to_owned(), rule)), "{bad}");
        }
        assert_eq!(claims(&jwt.optional_expiry(), "{}"), Ok(()));
    }

    #[test]
    fn issuer_and_audience() {
        let jwt = Jwt::new([Algorithm::HS256])
            .optional_expiry()
            .issuer("i")
            .audience("a");
        assert_eq!(claims(&jwt, r#"{"iss":"i","aud":"a"}"#), Ok(()));
        assert_eq!(claims(&jwt, r#"{"iss":"i","aud":["b","a"]}"#), Ok(()));
        for bad in [
            r#"{"iss":"i"}"#,
            r#"{"aud":"a"}"#,
            r#"{"iss":"i2","aud":"a"}"#,
            r#"{"iss":["i"],"aud":"a"}"#,
            r#"{"iss":"i","aud":["b"]}"#,
            r#"{"iss":"i","aud":{"a":"a"}}"#,
        ] {
            assert!(claims(&jwt, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn headers_and_signatures() {
        let jwt = Jwt::new([Algorithm::HS256, Algorithm::ES256]).optional_expiry();
        let check = |header: &str, signature: &[u8]| {
            jwt.check_at(&token(header, "{}", signature), NOW)
                .map_err(|m| m.rule())
        };
        assert_eq!(check(r#"{"alg":"HS256"}"#, &[1; 32]), Ok(()));
        assert_eq!(check(r#"{"alg":"ES256"}"#, &[1; 64]), Ok(()));
        assert_eq!(check(r#"{"alg":"ES256"}"#, &[0; 64]), Err(Rule::Signature));
        assert_eq!(check(r#"{"alg":"HS256"}"#, &[]), Err(Rule::Signature));
        for header in ["none", "None", "hs256", "RS256", ""] {
            let header = format!(r#"{{"alg":"{header}"}}"#);
            assert_eq!(check(&header, &[]), Err(Rule::Algorithm), "{header}");
        }
        assert_eq!(check("{}", &[1; 32]), Err(Rule::Algorithm));
        assert_eq!(
            check(r#"{"alg":"none","alg":"HS256"}"#, &[1; 32]),
            Err(Rule::Duplicate)
        );
        assert_eq!(
            check(r#"{"alg":"HS256","crit":["b64"]}"#, &[1; 32]),
            Err(Rule::Unexpected)
        );
    }

    #[test]
    fn the_signature_is_verified_with_the_given_function() {
        let jwt = Jwt::default().optional_expiry().verify_with(|signed| {
            signed.key_id == Some("k")
                && signed.message.starts_with(b"ey")
                && signed.signature[0] == 1
        });
        let header = r#"{"alg":"HS256","kid":"k"}"#;
        assert!(jwt.check_at(&token(header, "{}", &[1; 32]), NOW).is_ok());
        assert!(jwt.check_at(&token(header, "{}", &[2; 32]), NOW).is_err());
        assert!(format!("{jwt:?}").contains("verifies_signatures: true"));
    }

    #[test]
    fn each_token_has_a_single_text() {
        let good = token(r#"{"alg":"HS256"}"#, r#"{"exp":1800000000}"#, &[1; 32]);
        let jwt = Jwt::default();
        assert!(jwt.check_at(&good, NOW).is_ok());
        for bad in [
            format!("{good}="),
            format!("{good}."),
            format!(" {good}"),
            good.replace('.', ".."),
            // Changes bits that the decoder of the first layer could ignore.
            format!("{}F", good.strip_suffix('E').unwrap()),
            String::new(),
            "..".to_owned(),
        ] {
            assert!(jwt.check_at(&bad, NOW).is_err(), "{bad}");
        }
    }

    proptest! {
        #[test]
        fn base64_agrees_with_another_decoder(bytes: Vec<u8>, text in "[A-Za-z0-9_=+/-]{0,12}") {
            prop_assert_eq!(base64url(&BASE64_URL_SAFE_NO_PAD.encode(&bytes)), Some(bytes));
            prop_assert_eq!(base64url(&text), BASE64_URL_SAFE_NO_PAD.decode(&text).ok());
        }

        #[test]
        fn never_panics(token in "\\PC{0,40}", dots in "[a-zA-Z0-9]{0,9}\\.[a-zA-Z0-9]{0,9}\\.[a-z]{0,9}") {
            prop_assert!(Jwt::default().check(&token).is_err());
            prop_assert!(Jwt::default().check(&dots).is_err());
        }
    }
}
