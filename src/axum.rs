use crate::{CounterCheck, Disagreement, Endpoint, Error, Mismatch, Rule};
use axum::{
    body::Body,
    extract::{FromRequest, FromRequestParts, Request},
    handler::Handler,
    response::{IntoResponse, Response},
};
use bytes::{Bytes, BytesMut};
use http::{Method, StatusCode, request::Parts};
use http_body::{Body as _, Frame, SizeHint};
use std::{
    collections::{HashMap, VecDeque},
    future::poll_fn,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tower_layer::Layer;
use tower_service::Service;

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

#[cfg_attr(docsrs, doc(cfg(feature = "axum-08")))]
impl CounterCheck {
    /// Wraps an axum handler, whose signature does not change.
    ///
    /// The second check acts between the first one and the handler: after every
    /// middleware and extractor has accepted the request, and before any code of the
    /// handler runs. If an extractor rejects the request, the client receives that answer
    /// and nothing is reported.
    ///
    /// When [enforced](Self::enforce), a request that does not pass gets an empty
    /// `400 Bad Request`, or `401 Unauthorized` if it is because of its token. When it is
    /// not, the handler runs, and there is a report unless it answers with a 4xx status.
    ///
    /// ```
    /// use axum::{Json, Router, routing::post};
    /// use counter_check::CounterCheck;
    ///
    /// async fn create_user(Json(user): Json<serde_json::Value>) { /* … */ }
    ///
    /// fn app(checks: &CounterCheck) -> Result<Router, counter_check::Error> {
    ///     Ok(Router::new().route(
    ///         "/users",
    ///         post(checks.confirm("POST /users", create_user)?),
    ///     ))
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// If there is no such endpoint.
    pub fn confirm<H>(&self, endpoint: &str, handler: H) -> Result<Confirmed<H>, Error> {
        let mould = self.endpoints.get(endpoint);
        let mould = mould.ok_or_else(|| Error::Endpoint(endpoint.to_owned()))?;
        let check = Arc::new(Check::new(self, endpoint, mould));
        Ok(Confirmed { handler, check })
    }

    /// A layer for a whole router, which recognises the endpoints by their path.
    ///
    /// It sees the request before the application does. If it is not
    /// [enforced](Self::enforce), it waits for the answer, and there is a report unless
    /// the status is 4xx. If it is, it cannot know what the application would have
    /// answered, so it also takes care of ordinary mistakes, with an empty response.
    /// [`confirm`](Self::confirm) does not have this problem.
    ///
    /// The paths of the document must be those that the layer receives. Requests to other
    /// paths go through unchecked.
    #[must_use]
    pub fn layer(&self) -> WatchLayer {
        let mut routes = HashMap::<_, Vec<_>>::new();
        for (name, endpoint) in &self.endpoints {
            let (method, path) = name.split_once(' ').unwrap_or_default();
            if let Ok(method) = method.parse::<Method>() {
                let key = (method, path.split('/').count());
                routes
                    .entry(key)
                    .or_default()
                    .push(Arc::new(Check::new(self, name, endpoint)));
            }
        }
        for checks in routes.values_mut() {
            // `/users/me` goes before `/users/{id}`, as `m` goes before `{`.
            checks.sort_by(|a, b| a.endpoint.path.cmp(&b.endpoint.path));
        }
        WatchLayer {
            routes: Arc::new(routes),
        }
    }
}

/// What is needed to check the requests of one endpoint.
struct Check {
    name: String,
    endpoint: Endpoint,
    checks: CounterCheck,
}

impl Check {
    fn new(checks: &CounterCheck, name: &str, endpoint: &Endpoint) -> Self {
        let mut checks = checks.clone();
        checks.endpoints.clear();
        Self {
            name: name.to_owned(),
            endpoint: endpoint.clone(),
            checks,
        }
    }

    /// Reads the body if needed, and returns the same request.
    async fn verdict(&self, request: Request) -> (Request, Result<(), Mismatch>) {
        let (parts, mut body) = request.into_parts();
        let verdict = match self.endpoint.check_head(&parts) {
            Ok(()) => self.body_verdict(&parts, &mut body).await,
            wrong => wrong,
        };
        (Request::from_parts(parts, body), verdict)
    }

    async fn body_verdict(&self, parts: &Parts, body: &mut Body) -> Result<(), Mismatch> {
        if !self
            .endpoint
            .reads_body(&parts.headers, body.is_end_stream())?
        {
            return Ok(());
        }
        match read(body, self.checks.max_body).await {
            // A chunked body can turn out to be empty.
            Read::All(bytes) if bytes.is_empty() => {
                self.endpoint.reads_body(&parts.headers, true).map(drop)
            }
            Read::All(bytes) => self.endpoint.check_body(&bytes),
            Read::TooLarge => Err(Mismatch::new("body", Rule::TooLarge)),
            Read::Broken => Err(Mismatch::new("body", Rule::Syntax)),
        }
    }

    fn report(&self, mismatch: Mismatch, blocked: bool) {
        let endpoint = self.name.clone();
        (self.checks.report)(&Disagreement {
            endpoint,
            mismatch,
            blocked,
        });
    }

    fn block(&self, mismatch: Mismatch) -> Response {
        let token =
            mismatch.place().starts_with("token") || mismatch.place() == "header authorization";
        self.report(mismatch, true);
        let status = if token {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::BAD_REQUEST
        };
        status.into_response()
    }

    /// Reports a request that has been answered, unless the application refused it too.
    fn review(&self, verdict: Result<(), Mismatch>, status: StatusCode) {
        if let Err(mismatch) = verdict
            && !status.is_client_error()
        {
            self.report(mismatch, false);
        }
    }
}

enum Read {
    All(Bytes),
    TooLarge,
    Broken,
}

/// Reads a body up to a limit, and leaves an equivalent one in its place.
async fn read(body: &mut Body, limit: usize) -> Read {
    if usize::try_from(body.size_hint().lower()).is_ok_and(|size| size > limit) {
        return Read::TooLarge;
    }
    let mut rest = std::mem::take(body);
    let mut chunks = VecDeque::new();
    let mut trailers = None;
    let mut size = 0_usize;
    let end = loop {
        match poll_fn(|cx| Pin::new(&mut rest).poll_frame(cx)).await {
            None => break None,
            Some(Err(error)) => break Some((Read::Broken, Err(error))),
            Some(Ok(frame)) => match frame.into_data() {
                Ok(data) => {
                    size = size.saturating_add(data.len());
                    chunks.push_back(data);
                    if size > limit {
                        break Some((Read::TooLarge, Ok(rest)));
                    }
                }
                Err(frame) => trailers = Some(frame),
            },
        }
    };
    if let Some((read, rest)) = end {
        let frames = chunks
            .into_iter()
            .map(|chunk| Ok(Frame::data(chunk)))
            .collect();
        *body = Body::new(match rest {
            Ok(rest) => Replay {
                frames,
                rest: Some(rest),
            },
            Err(error) => {
                let mut frames: VecDeque<_> = frames;
                frames.push_back(Err(error));
                Replay { frames, rest: None }
            }
        });
        return read;
    }
    let bytes = match (chunks.pop_front(), chunks.is_empty()) {
        (Some(only), true) => only,
        (first, _) => {
            let mut all = BytesMut::with_capacity(size);
            first
                .into_iter()
                .chain(chunks)
                .for_each(|chunk| all.extend_from_slice(&chunk));
            all.freeze()
        }
    };
    *body = match trailers {
        None => Body::from(bytes.clone()),
        Some(trailers) => {
            let frames = [Ok(Frame::data(bytes.clone())), Ok(trailers)].into();
            Body::new(Replay { frames, rest: None })
        }
    };
    Read::All(bytes)
}

/// What has been read of a body, followed by the rest.
struct Replay {
    frames: VecDeque<Result<Frame<Bytes>, axum::Error>>,
    rest: Option<Body>,
}

impl http_body::Body for Replay {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        if let Some(frame) = self.frames.pop_front() {
            return Poll::Ready(Some(frame));
        }
        match &mut self.rest {
            Some(rest) => Pin::new(rest).poll_frame(cx),
            None => Poll::Ready(None),
        }
    }

    fn size_hint(&self) -> SizeHint {
        let frames = self.frames.iter().flatten().filter_map(Frame::data_ref);
        let read = frames.fold(0_u64, |size, data| size.saturating_add(data.len() as u64));
        let rest = self
            .rest
            .as_ref()
            .map(http_body::Body::size_hint)
            .unwrap_or_default();
        let mut hint = SizeHint::new();
        hint.set_lower(rest.lower().saturating_add(read));
        hint
    }
}

/// A handler with a second check. See [`CounterCheck::confirm`].
#[cfg_attr(docsrs, doc(cfg(feature = "axum-08")))]
#[derive(Clone)]
pub struct Confirmed<H> {
    handler: H,
    check: Arc<Check>,
}

impl<H> std::fmt::Debug for Confirmed<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Confirmed").field(&self.check.name).finish()
    }
}

/// The same as axum does for functions, with a step before calling them.
macro_rules! confirm {
    ($($part:ident)* | $last:ident) => {
        #[allow(non_snake_case, unused_mut)]
        impl<F, Fut, S, Res, M, $($part,)* $last> Handler<(M, $($part,)* $last,), S> for Confirmed<F>
        where
            F: FnOnce($($part,)* $last,) -> Fut + Clone + Send + Sync + 'static,
            Fut: Future<Output = Res> + Send,
            S: Send + Sync + 'static,
            Res: IntoResponse,
            $($part: FromRequestParts<S> + Send,)*
            $last: FromRequest<S, M> + Send,
        {
            type Future = BoxFuture<Response>;

            fn call(self, request: Request, state: S) -> Self::Future {
                Box::pin(async move {
                    let (mut parts, mut body) = request.into_parts();
                    let mut verdict = self.check.endpoint.check_head(&parts);
                    $(
                        let $part = match $part::from_request_parts(&mut parts, &state).await {
                            Ok(value) => value,
                            Err(rejection) => return rejection.into_response(),
                        };
                    )*
                    // Not before, so that nobody makes the server read a body in vain.
                    if verdict.is_ok() {
                        verdict = self.check.body_verdict(&parts, &mut body).await;
                    }
                    let request = Request::from_parts(parts, body);
                    let $last = match $last::from_request(request, &state).await {
                        Ok(value) => value,
                        Err(rejection) => return rejection.into_response(),
                    };
                    let verdict = match verdict {
                        Err(mismatch) if self.check.checks.enforce => {
                            return self.check.block(mismatch);
                        }
                        verdict => verdict,
                    };
                    let response = (self.handler)($($part,)* $last,).await.into_response();
                    self.check.review(verdict, response.status());
                    response
                })
            }
        }
    };
}

confirm!(| T1);
confirm!(T1 | T2);
confirm!(T1 T2 | T3);
confirm!(T1 T2 T3 | T4);
confirm!(T1 T2 T3 T4 | T5);
confirm!(T1 T2 T3 T4 T5 | T6);
confirm!(T1 T2 T3 T4 T5 T6 | T7);
confirm!(T1 T2 T3 T4 T5 T6 T7 | T8);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 | T9);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 | T10);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 T10 | T11);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 T10 T11 | T12);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 T10 T11 T12 | T13);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 T10 T11 T12 T13 | T14);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 T10 T11 T12 T13 T14 | T15);
confirm!(T1 T2 T3 T4 T5 T6 T7 T8 T9 T10 T11 T12 T13 T14 T15 | T16);

impl<F, Fut, S, Res> Handler<((),), S> for Confirmed<F>
where
    F: FnOnce() -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Res> + Send,
    S: Send + Sync + 'static,
    Res: IntoResponse,
{
    type Future = BoxFuture<Response>;

    fn call(self, request: Request, _: S) -> Self::Future {
        Box::pin(async move {
            let verdict = match self.check.verdict(request).await.1 {
                Err(mismatch) if self.check.checks.enforce => return self.check.block(mismatch),
                verdict => verdict,
            };
            let response = (self.handler)().await.into_response();
            self.check.review(verdict, response.status());
            response
        })
    }
}

type Routes = HashMap<(Method, usize), Vec<Arc<Check>>>;

/// A layer that checks a whole router. See [`CounterCheck::layer`].
#[cfg_attr(docsrs, doc(cfg(feature = "axum-08")))]
#[derive(Clone)]
pub struct WatchLayer {
    routes: Arc<Routes>,
}

impl std::fmt::Debug for WatchLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchLayer").finish_non_exhaustive()
    }
}

impl<T> Layer<T> for WatchLayer {
    type Service = Watch<T>;

    fn layer(&self, inner: T) -> Watch<T> {
        let routes = Arc::clone(&self.routes);
        Watch { inner, routes }
    }
}

/// The service that [`WatchLayer`] creates.
#[cfg_attr(docsrs, doc(cfg(feature = "axum-08")))]
#[derive(Clone)]
pub struct Watch<T> {
    inner: T,
    routes: Arc<Routes>,
}

impl<T> std::fmt::Debug for Watch<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").finish_non_exhaustive()
    }
}

fn find(routes: &Routes, method: &Method, path: &str) -> Option<Arc<Check>> {
    let matches = |check: &&Arc<Check>| {
        let parts = check.endpoint.path.split('/');
        parts.zip(path.split('/')).all(|(part, segment)| {
            part == segment || part.starts_with('{') && part.ends_with('}') && !segment.is_empty()
        })
    };
    let candidates = routes.get(&(method.clone(), path.split('/').count()))?;
    candidates.iter().find(matches).cloned()
}

impl<T> Service<Request> for Watch<T>
where
    T: Service<Request, Response = Response> + Clone + Send + 'static,
    T::Future: Send,
    T::Error: Send,
{
    type Response = Response;
    type Error = T::Error;
    type Future = BoxFuture<Result<Response, T::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), T::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let path = request.uri().path();
        let mut check = find(&self.routes, request.method(), path);
        if check.is_none() && request.method() == Method::HEAD {
            check = find(&self.routes, &Method::GET, path); // as axum does
        }
        // The service that is ready is the one to call, not its copy.
        let next = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, next);
        Box::pin(async move {
            let Some(check) = check else {
                return inner.call(request).await;
            };
            let (request, verdict) = check.verdict(request).await;
            let verdict = match verdict {
                Err(mismatch) if check.checks.enforce => return Ok(check.block(mismatch)),
                verdict => verdict,
            };
            let response = inner.call(request).await?;
            check.review(verdict, response.status());
            Ok(response)
        })
    }
}
