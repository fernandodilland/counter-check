use crate::{Endpoint, Error, Jwt, Mismatch, document, endpoint::Bearer};
use http::request::Parts;
use std::{collections::BTreeMap, fmt, sync::Arc};

/// A request that the application accepted and this crate would not.
///
/// It is not an ordinary mistake of a client. Either the first check has a hole, or the
/// document does not say what the application does. Both deserve a look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disagreement {
    pub(crate) endpoint: String,
    pub(crate) mismatch: Mismatch,
    pub(crate) blocked: bool,
}

impl Disagreement {
    /// The endpoint, such as `POST /users`.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// What is wrong with the request.
    #[must_use]
    pub fn mismatch(&self) -> &Mismatch {
        &self.mismatch
    }

    /// Whether the request was stopped, instead of only reported.
    #[must_use]
    pub fn blocked(&self) -> bool {
        self.blocked
    }
}

impl fmt::Display for Disagreement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let action = if self.blocked { "blocked" } else { "accepted" };
        write!(f, "{} {action}, but {}", self.endpoint, self.mismatch)
    }
}

type Report = Arc<dyn Fn(&Disagreement) + Send + Sync>;

/// The second check of all the endpoints of an application.
///
/// It starts by only reporting. Once there are no false alarms, [`enforce`](Self::enforce)
/// it.
#[derive(Clone)]
pub struct CounterCheck {
    pub(crate) endpoints: BTreeMap<String, Endpoint>,
    gaps: Vec<String>,
    pub(crate) enforce: bool,
    pub(crate) max_body: usize,
    pub(crate) report: Report,
}

impl fmt::Debug for CounterCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CounterCheck")
            .field("endpoints", &self.endpoints.keys())
            .field("enforce", &self.enforce)
            .field("max_body", &self.max_body)
            .finish_non_exhaustive()
    }
}

impl Default for CounterCheck {
    fn default() -> Self {
        Self::new()
    }
}

impl CounterCheck {
    /// Without endpoints. Add them with [`endpoint`](Self::endpoint).
    #[must_use]
    pub fn new() -> Self {
        Self {
            endpoints: BTreeMap::new(),
            gaps: Vec::new(),
            enforce: false,
            max_body: 2 * 1024 * 1024,
            report: Arc::new(|disagreement| eprintln!("counter-check: {disagreement}")),
        }
    }

    /// Takes the endpoints from an `OpenAPI` 3 document, given as JSON.
    ///
    /// # Errors
    ///
    /// If the document is not JSON, is of another version or has references that cannot
    /// be followed.
    pub fn from_openapi(document: &str) -> Result<Self, Error> {
        let (endpoints, gaps) = document::read(document)?;
        Ok(Self {
            endpoints,
            gaps,
            ..Self::new()
        })
    }

    /// Adds or replaces an endpoint, whose name is like `POST /users/{id}`.
    #[must_use]
    pub fn endpoint(mut self, name: impl Into<String>, mut endpoint: Endpoint) -> Self {
        let name = name.into();
        let path = name.split_once(' ').map_or("", |(_, path)| path);
        path.clone_into(&mut endpoint.path);
        self.gaps
            .extend(endpoint.gaps.drain(..).map(|gap| format!("{name} {gap}")));
        self.endpoints.insert(name, endpoint);
        self
    }

    /// Checks the token of all the endpoints that require a bearer token.
    ///
    /// The document says which endpoints need one, but not the algorithms, the issuer or
    /// the audience.
    ///
    /// # Errors
    ///
    /// If no endpoint requires one.
    #[allow(clippy::needless_pass_by_value)] // like every other setting
    pub fn jwt(mut self, jwt: Jwt) -> Result<Self, Error> {
        let mut found = false;
        for bearer in self
            .endpoints
            .values_mut()
            .filter_map(|e| e.bearer.as_mut())
        {
            *bearer = Bearer::Jwt(Box::new(jwt.clone()));
            found = true;
        }
        if found {
            Ok(self)
        } else {
            Err(Error::NoBearer)
        }
    }

    /// Stops the requests that do not pass, instead of only reporting them.
    #[must_use]
    pub fn enforce(mut self, enforce: bool) -> Self {
        self.enforce = enforce;
        self
    }

    /// What to do with each disagreement, such as writing it to a log or counting it.
    ///
    /// By default, they are written to the standard error.
    #[must_use]
    pub fn on_disagreement(
        mut self,
        report: impl Fn(&Disagreement) + Send + Sync + 'static,
    ) -> Self {
        self.report = Arc::new(report);
        self
    }

    /// The largest body that is read, in bytes. A larger one that the application accepts
    /// is a disagreement, so it should not be less than the limit of the application.
    ///
    /// By default it is 2 MiB, like in axum.
    #[must_use]
    pub fn max_body(mut self, bytes: usize) -> Self {
        self.max_body = bytes;
        self
    }

    /// What the document asks for and this crate does not check.
    ///
    /// Look at it once, or compare it with a list in a test to know when it changes.
    #[must_use]
    pub fn unchecked(&self) -> &[String] {
        &self.gaps
    }

    /// Checks a request of an endpoint, without any framework. It does not report.
    ///
    /// Call it once the application has accepted the request, and before acting on it.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with the request. An endpoint that does not exist
    /// is also an error.
    pub fn check(&self, endpoint: &str, request: &Parts, body: &[u8]) -> Result<(), Mismatch> {
        match self.endpoints.get(endpoint) {
            Some(endpoint) => endpoint.check(request, body),
            None => Err(Mismatch::new("endpoint", crate::Rule::Missing)),
        }
    }
}
