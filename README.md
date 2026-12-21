# wikimisc
This is a Rust crate with MediaWiki-related functionality I find useful.
Primarily developing this for myself to use in my tools, but PRs welcome!

## Features

There are **no default features**. Every module sits behind a feature flag, so
you pull in only the code — and only the dependencies — you actually use:

```toml
[dependencies]
wikimisc = { version = "0.3", default-features = false, features = ["item-merger", "wikidata"] }
```

| Feature | Modules | Enables | Extra dependencies |
| --- | --- | --- | --- |
| `date` | `date`, `timestamp` | | `chrono`, `regex`, `thiserror` |
| `entity-id` | `entity_id` | | `serde`, `thiserror` |
| `lat-lon` | `lat_lon` | | `serde`, `thiserror` |
| `seppuku` | `seppuku` | | `tokio` |
| `process-stats` | `process_stats` | | |
| `sandbox` | `sandbox` (optional Landlock filesystem/TCP policy, Linux; no-op elsewhere) | | `log`, `serde`, `thiserror` (`landlock` on Linux) |
| `retry` | `retry` | | `tokio` |
| `title` | `title`, `commons` | | `md5` |
| `escape` | `escape` | | |
| `logging` | `logging` | | `tracing-log`, `tracing-subscriber` |
| `toolforge` | `toolforge_app`, re-export of `toolforge` | | `toolforge` |
| `mediawiki` | re-export of `mediawiki` | | `mediawiki` |
| `wikibase` | re-exports of `wikibase` and `mediawiki` | `mediawiki` | `wikibase` |
| `http` | `http` (`user_agent!`, clients, retried requests) | `retry` | `httpdate`, `reqwest`, `serde`, `serde_json`, `thiserror`, `tokio` |
| `shutdown` | `shutdown` (`shutdown_signal`: SIGTERM/SIGINT) | | `log`, `tokio` |
| `jsonp` | `jsonp` (callback validation, wrapping) | | |
| `server` | `server` (axum glue: graceful serve, listen address, layers, CORS, health, JSONP responses) | `jsonp`, `shutdown`, `toolforge` | `axum`, `log`, `serde`, `serde_json`, `tokio`, `tower-http` |
| `sparql` | `sparql_value`, `sparql_results`, `sparql_tsv`, `sparql_endpoint`, `sparql_rewrite`, `sparql_util` | `entity-id`, `lat-lon` | `regex`, `serde`, `serde_json`, `urlencoding` |
| `sparql-table` | `sparql_table`, `sparql_table_trait`, `sparql_table_vec` | `sparql` | `thiserror` |
| `sparql-client` | `sparql_client`, `sparql_retry` | `http`, `retry`, `sparql-table` | `csv`, `reqwest`, `tempfile`, `thiserror`, `tokio` |
| `site-matrix` | `site_matrix` | `wikibase` | `serde_json`, `thiserror`, `tokio` |
| `wikidata` | `wikidata` | `entity-id`, `wikibase` | `futures`, `reqwest`, `serde`, `serde_json`, `thiserror`, `tokio` |
| `labels` | `labels` | | `serde_json` |
| `statements` | `statements` | `date`, `entity-id`, `wikibase` | `chrono` |
| `external-id` | `external_id` | `entity-id`, `statements`, `wikibase` | `chrono`, `regex`, `serde` |
| `item-merger` | `item_merger`, `merge_diff` | `external-id` | `regex`, `serde`, `serde_json` |
| `database` | `toolforge`'s `db` and `pool` modules, re-export of `mysql_async` (from `toolforge::pool`) | `toolforge` | `toolforge` (feature `wikipool`) |
| `cache` | `cache` (single-value, keyed and bounded async caches) | | `tokio` |
| `format` | `format` (`thousands`) | | |
| `wiki` | `wiki` (validated Wikimedia wiki names, database names and URLs) | | `percent-encoding`, `thiserror` |
| `wiki-api` | `wiki_api` (common MediaWiki Action API requests) | `wiki`, `escape`, `http` | `reqwest`, `serde_json`, `thiserror`, `tokio` |
| `replicas` | `replicas` (replica pools, category trees, link counts, entity pages) | `database`, `wiki` | `thiserror` |
| `oauth1` | `oauth1` (MediaWiki OAuth 1.0a and encrypted cookie sessions) | `wiki` | `axum`, `axum-extra`, `base64`, `hmac`, `rand`, `reqwest`, `serde`, `serde_json`, `sha1`, `thiserror`, `time` |
| `web` | `web` (PHP-style request parameters, signed session cookies, static-file allowlist) | `server` | `percent-encoding`, `serde_urlencoded`, `thiserror` |
| `ssrf` | `http::ssrf` (guarded outbound clients, IP-literal and DNS checks) | `http` | `log`, `reqwest`, `thiserror`, `tokio` |
| `telemetry-wire` | `telemetry_wire` (push format for both client and dashboard) | | `serde` |
| `telemetry` | `telemetry`, re-export of `metrics` | `process-stats`, `telemetry-wire` | `log`, `metrics`, `metrics-util`, `reqwest`, `serde`, `thiserror`, `tokio` |
| `full` | everything above | all | all |

Some features interact:

- `external-id` + `wikidata` adds the Wikidata-search methods on `ExternalId`
  (`search_wikidata_single_item_with`, `get_item_for_external_id_value_with`, …).
- `server` + `telemetry` adds `server::request_metrics`, and makes
  `server::serve` report the shutdown to the dashboard.
- `labels` alone works on entity JSON (`json_term`, `best_statements_json`,
  `RankFilter::apply_json`, …) and language codes; with `wikibase` it also
  takes `wikibase` entities and statements (`label_in`, `best_statements`,
  `RankFilter::apply`, `rank_from_uri`).
- `shutdown` and `jsonp` are the framework-free parts of `server`, for tools
  that only need to catch SIGTERM or check a JSONP callback; `server`
  re-exports them as `server::shutdown_signal` and `server::jsonp`.
- `entity-id` + `database` lets the ID types bind as numbers in `mysql_async`
  queries; `entity-id` + `wikibase` converts `EntityKind` to `wikibase::EntityType`.

## Shared helpers for tools

Code that several tools used to carry their own copy of:

- **Entity IDs** (`entity_id`): `ItemId`, `PropertyId`, `LexemeId`,
  `MediaInfoId`, `EntitySchemaId`, `FormId`, `SenseId` and the `EntityId` enum.
  `"Q42".parse()` accepts the canonical form only; `ItemId::parse_lenient`
  takes what users type or paste (`q42`, `42`, entity URIs, page URLs, `wd:Q42`);
  `from_uri` takes SPARQL/RDF entity URIs. Displayed IDs are always canonical,
  so they are safe to splice into SPARQL and URLs.
- **HTTP** (`http`, `retry`): `user_agent!()` builds a policy-conformant user
  agent from the calling crate's metadata; `client_builder(ua)` sets timeouts
  and gzip; `HttpRetryPolicy::new(3).send(request)` retries rate limiting,
  5xx and transport failures, honouring `Retry-After` (seconds or HTTP date).
  `RetryPolicy<E>` works for any error type.
- **Titles and URLs** (`title`, `commons`): DB-key/display forms, MediaWiki
  normalisation and `ucfirst`, namespace stripping, `wfUrlencode`-style page
  URLs, permalinks, and Commons file, `Special:FilePath`, upload and thumbnail
  URLs. **Escaping** (`escape`): HTML, HTML text, XML.
- **Wikibase data**: `date::Date` builds and parses Wikibase times both ways
  (BCE, Julian, precisions); `statements` builds snaks and the usual references
  from typed IDs; `labels` picks labels and best-ranked statements with language
  fallback; `lat_lon` parses WKT and computes distances and bounding boxes;
  `sparql_util` builds `VALUES` clauses, literals and QLever-compatible label
  patterns.
- **Wikidata API** (`wikidata`): batched `get_entities`, `items_for_titles`,
  `search` with `CirrusQuery`. `Wikidata::new` takes your user agent.
- **Sites, API and replicas** (`wiki`, `wiki-api`, `replicas`): validated
  `Wiki` names, hosts, database names and URLs; the common Action API
  requests, plus `wiki_api::Client` for POSTed parameter lists and
  `query_continue`; replica pools (`Replicas::builder` for custom timeouts and
  pool sizes) and the category/link/entity-page queries several tools share.
  `server::{is_same_origin, moved}` are here for write endpoints and legacy
  redirects.
- **OAuth 1.0a** (`oauth1`): `Consumer`, `Token` and `OAuth` (all with
  redacted `Debug`), signed requests including multipart uploads, and
  encrypted cookie sessions.
- **Sandbox** (`sandbox`): `Policy` (plain value, testable anywhere: read-only,
  read-write, TCP connect/bind ports), `Policy::system()` for the DNS/TLS/proc
  paths, kernel ABI probing (`support()`/`status()`), `apply()`, and
  `enforce(mode, &policy)` for `off`/`best-effort`/`require`. Apply it before
  building the Tokio runtime; see the module docs for the pitfalls, the log
  line and migrating from a local `sandbox.rs`.
- **Outbound HTTP safety** (`ssrf`): obtain untrusted clients through
  `Target::Untrusted` and fetch with `get_guarded`; IP literals in private,
  loopback, link-local or reserved ranges are refused before the request,
  redirects are re-checked, and the DNS resolver drops hostnames that point
  into those ranges.
- **Sessions** (`web::session`): a signed stateless cookie (`SessionKey`),
  standard `Set-Cookie` attributes, cookie parsing and safe return paths.
- **Web plumbing** (`web`): merging query and form parameters the way PHP's
  `$_REQUEST` did, and the `public_html` extension allowlist that keeps
  source files and secrets unserved.
- **Services** (`server`, `logging`): `shutdown_signal`, `listen_addr`,
  graceful `serve`, standard layers, Wikimedia CORS (including gadgets'
  `Api-User-Agent` header), health checks and JSONP; `logging` can write to
  stdout and take an explicit filter that beats the environment variable;
  `logging::init()` sets up `tracing` with a `log` bridge. With `telemetry`:
  `telemetry::install[_web|_bot]` for the usual setup,
  `TelemetryBuilder::install_or_log` for the rest, request metrics, and
  `Seppuku::watch` for probe-based watchdogs.

## Telemetry: the service dashboard

`telemetry` (feature `telemetry`) pushes a long-running service's health to the
[Buggregator service dashboard](https://magnustools.toolforge.org/buggregator/#/dashboard)
once a minute: memory against its limit, CPU, threads, open files, plus
whatever the service records through the re-exported [`metrics`](https://docs.rs/metrics)
macros. When the process ends on SIGTERM/SIGINT, a fatal panic, or a `Seppuku`
watchdog kill, a final push records why, so the dashboard can tell planned
restarts from crashes.

```rust,no_run
use wikimisc::telemetry::{Level, Telemetry};

async fn example() -> Result<(), wikimisc::telemetry::TelemetryError> {
    // Token from the config (`TelemetryConfig`) or $DASHBOARD_TOKEN.
    let telemetry = Telemetry::builder("web")
        .version(env!("CARGO_PKG_VERSION"))
        .install()?;
    wikimisc::metrics::gauge!("queue_length").set(42.0);
    telemetry.event(Level::Warn, "maxlag, backing off");
    Ok(())
}
```

- The component name (`"web"`, `"bot"`, …) separates processes of one service;
  the token decides which service a push belongs to. Register a service and get
  its token with `scripts/buggregator/dashboard/dashboard.php add <name>` in
  magnustools.
- The push URL (`TelemetryConfig::url`, `$DASHBOARD_URL`) must be https, so the
  token never travels in clear text; plain http is accepted only to localhost.
- SIGTERM/SIGINT handling is on by default: final push, then exit with 143/130.
  A service with its own graceful shutdown turns it off with
  `.handle_signals(false)` and calls `telemetry.shutdown(ExitReason::Shutdown(…))`
  when done.
- `record_http_request(status, duration)` gives web services request counts and
  latency from their middleware. `ignore_label("route")` merges series split by
  a label with many values; `install_alongside(prometheus_recorder)` keeps an
  existing `/metrics` endpoint working.
- Telemetry leaves the service: event messages and exit-reason details must not identify
  anyone (no user names or ids, page titles, query strings, IPs, raw error text). A panic is
  reported by its source location only. Keep the specifics in the local log.
- Pushing never blocks or fails the service. Unchanged counters are not resent,
  and a failed push is caught up by the next one.

## SPARQL: WDQS and QLever

`SparqlClient` (feature `sparql-client`) queries any SPARQL 1.1 endpoint — the
Wikidata Query Service (Blazegraph, and QLever as WDQS v2) in particular — and
returns a `SparqlApiResult`, a `SparqlTableVec`, raw JSON, a boolean (`ask`), a
CSV reader, or decoded TSV (`query_tsv`, for very large results). Where it is
sent, and which prefixes go with it, is a `SparqlEndpoint`:

```rust
use wikimisc::sparql_client::{SparqlClient, SparqlError};
use wikimisc::sparql_endpoint::SparqlEndpoint;

// Wikimedia's user-agent policy asks for contact information.
const USER_AGENT: &str = "MyTool/1.0 (https://example.org/mytool; mytool@example.org)";

async fn example() -> Result<(), SparqlError> {
    // Wikidata's main graph on WDQS v2. Scholarly articles are in a graph of
    // their own: `SparqlEndpoint::wikidata_scholarly()`.
    let wikidata = SparqlClient::new(SparqlEndpoint::wikidata_main(), USER_AGENT)?
        .with_retries(2);
    let table = wikidata
        .query_table("SELECT ?item ?coord WHERE { ?item wdt:P625 ?coord } LIMIT 10")
        .await?;

    // Any other endpoint, with prefixes of its own. A prefix the query
    // declares itself is not added again.
    let endpoint = SparqlEndpoint::new("https://example.org/sparql")
        .with_prefix("ex", "http://example.org/ns#");
    let found = SparqlClient::new(endpoint, USER_AGENT)?
        .ask("ASK { ?s ex:p ?o }")
        .await?;
    println!("{} rows; found: {found}", table.len());
    Ok(())
}
```

The presets are named by graph, not by backend, so a host name change at the
v2 cutover is a wikimisc update: `wikidata_main()` and `wikidata_scholarly()`
(WDQS v2), `wdqs()` and `wdqs_scholarly()` (WDQS v1, until it is shut down), and `qlever_wikidata()`
(QLever's own instance in Freiburg, not Wikimedia's).

`with_retries(n)` retries what may go away on its own — rate limiting (after
the `Retry-After` wait, unless that is over a minute), other 5xx errors, failed
connections — and never a timeout or a 4xx. `with_retry_policy` tunes the
backoff and can log each retry.

`SparqlError` tells apart what a caller may want to react to differently: a
query timeout (`Timeout`), rate limiting with the requested wait
(`RateLimited`), any other error response with the endpoint's own message
(`Endpoint` — e.g. a syntax error), a body that is not a valid result
(`InvalidResponse`), and one larger than the limit set with
`with_max_response_bytes` (`ResponseTooLarge`) — a runaway query can make an
endpoint stream hundreds of megabytes before its own timeout cuts it off. The
engines report these differently — QLever as JSON, and a timeout as HTTP 429;
WDQS v2 as JSON, and a timeout as HTTP 504; Blazegraph as a Java stack trace —
and the client reads all of them.

Values parse the same from either engine (`Point(…)` and `POINT(…)`, a missing
`Z` on very large years, and so on). Literals are otherwise passed through as
the engine wrote them, so a decimal can read `3700577` from WDQS and
`3700577.0` from QLever.

Parsing a large result happens on a blocking thread when the client is used
inside a tokio runtime, so it does not stall other tasks on the same executor
thread; outside a runtime it parses inline (the crate does not pull in a
runtime of its own).

### Rewriting Blazegraph queries

Queries written for WDQS v1 may use Blazegraph-only features that QLever (and
so WDQS v2) rejects. `sparql_rewrite` (feature `sparql`) rewrites them into
standard SPARQL 1.1, following Wikimedia's
[migration guide](https://www.wikidata.org/wiki/Wikidata:SPARQL_query_service/WDQS_backend_update/Migrate).
It splices the query text, so formatting and comments survive, and leaves a
query it cannot rewrite unchanged. It handles named subqueries
(`rewrite_named_subqueries`, which inlines `WITH { … } AS %name` /
`INCLUDE %name` as subqueries; run it first) and `SERVICE wikibase:label`.
`rewrite_for_qlever` runs both, plus rewrites of codepoint escapes, date and
duration literals QLever silently never matches, `wikibase:isSomeValue`,
`SERVICE wikibase:around` and `(SAMPLE(?x) AS ?x)`-style aggregates:

```rust
use wikimisc::sparql_rewrite::{LabelServiceRewrite, rewrite_label_service};

let query = "SELECT ?item ?itemLabel WHERE {
  ?item wdt:P31 wd:Q146 .
  SERVICE wikibase:label { bd:serviceParam wikibase:language \"en\" . }
}";
// Say which outputs you read from the results; others are not computed.
match rewrite_label_service(query, |variable| variable == "itemLabel") {
    LabelServiceRewrite::Rewritten(rewritten) => assert!(!rewritten.contains("SERVICE")),
    LabelServiceRewrite::Unchanged | LabelServiceRewrite::Unsupported(_) => unreachable!(),
}
```

## Databases

The `database` feature enables the [`toolforge`](https://docs.rs/toolforge)
crate's `wikipool` feature: connection information (`toolforge::db`), the
extension-database routing (`toolforge::db::ExtensionDb`), and policy-compliant
pools for the Wiki Replicas, ToolsDB and other servers (`toolforge::pool`'s
`WikiPool`, `ToolsDbPool` and `CustomPool`). wikimisc re-exports both
`toolforge` and the `mysql_async` those pools are built on, so use
`wikimisc::mysql_async` rather than a direct dependency, which would have to
match its version exactly:

```rust,no_run
use wikimisc::toolforge::db::Cluster;
use wikimisc::toolforge::pool::WikiPool;

async fn commons_links() -> wikimisc::toolforge::Result<()> {
    let pool = WikiPool::new(Cluster::Web)?;
    // `links.commonswiki.web.db.svc.wikimedia.cloud` on Toolforge.
    let _conn = pool.connect_for_tables("commonswiki", &["page", "pagelinks"]).await?;
    Ok(())
}
```

## Errors

Fallible APIs return concrete `thiserror` enums, **one per feature**, rather than
a single crate-wide error type. A feature's error enum only ever names types from
that feature's own dependencies, so enabling or disabling a feature never changes
the shape of another feature's error type:

| Feature | Error type |
| --- | --- |
| `date` | `date::DateError` |
| `entity-id` | `entity_id::EntityIdError` |
| `http` | `http::HttpError` |
| `lat-lon` | `lat_lon::LatLonError` |
| `sparql-table` | `sparql_table::SparqlTableError` |
| `sparql-client` | `sparql_client::SparqlError` |
| `site-matrix` | `site_matrix::SiteMatrixError` |
| `wikidata` | `wikidata::WikidataError` |
| `wiki-api` | `wiki_api::WikiApiError` |
| `replicas` | `replicas::ReplicasError` |
| `oauth1` | `oauth1::OAuthError` |
| `ssrf` | `http::ssrf::SsrfError` |
| `database` | `toolforge::Error` (from the `toolforge` crate) |
| `telemetry` | `telemetry::TelemetryError` |

All of these implement `std::error::Error`, so a downstream crate that uses
several features can fold them into its own error type with
`#[from]`/`#[source]`, or erase them behind `Box<dyn Error>` or `anyhow`.

Nothing in this crate panics on a non-test code path: no `unwrap`, `expect`,
`panic!`, out-of-bounds indexing, or arithmetic that can underflow. Fallible
work returns the error types above, and operations with a sensible empty result
return `Option`. This is enforced by
`#![cfg_attr(not(test), warn(clippy::unwrap_used, clippy::expect_used, clippy::panic))]`
plus `-D warnings` in CI.

## Development

```bash
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
```

CI also builds and tests each feature in isolation, so a module that only
compiles when a neighbouring feature happens to be enabled will fail the build.

Properties that example-based tests cannot enumerate are checked with
`proptest` and run as part of `cargo test`: the SPARQL tokenizer's token spans
and re-tokenization, and the static-file allowlist's "never serve anything
hidden or outside the tree" invariant.

The SPARQL rewriters and the static-file allowlist also have libFuzzer targets
in `fuzz/`. They need nightly and `cargo-fuzz`, and run on a schedule in CI:

```bash
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run sparql_rewrite
cargo +nightly fuzz run static_files
```

