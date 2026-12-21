//! Manages a site matrix for all sites in the WikiVerse.

use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use thiserror::Error;
use tokio::sync::RwLock;
use wikibase::mediawiki::media_wiki_error::MediaWikiError;
use wikibase::mediawiki::prelude::*;

/// Failure modes of [`SiteMatrix`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SiteMatrixError {
    /// The `sitematrix` key of the API response is not a JSON object, so the
    /// site list cannot be walked.
    #[error("sitematrix is not an object")]
    NotAnObject,

    /// No site in the matrix matches the requested wiki.
    #[error("cannot find server for wiki '{0}'")]
    UnknownWiki(String),

    /// Talking to the MediaWiki API failed.
    #[error(transparent)]
    MediaWiki(#[from] MediaWikiError),
}

/// The sites of a wiki farm (Wikimedia's, via the `sitematrix` API module),
/// for turning database names (`enwiki`) into server URLs and API clients.
///
/// Clones share the [`Self::cached_api_for_wiki`] cache.
#[derive(Debug, Clone, Default)]
pub struct SiteMatrix {
    site_matrix: Value,
    /// Sent by the `Api`s built here; that of the `Api` the matrix was loaded
    /// with.
    user_agent: Option<String>,
    api_cache: Arc<RwLock<HashMap<String, Api>>>,
    /// Lookup maps built on first use and shared by clones.
    lookup: Arc<OnceLock<LookupMaps>>,
}

/// Site lookups precomputed from the matrix: normalised wiki name to URL, and
/// URL to the raw database name.
#[derive(Debug, Default)]
struct LookupMaps {
    url_by_wiki: HashMap<String, String>,
    wiki_by_url: HashMap<String, String>,
}

impl LookupMaps {
    fn from_site_matrix(site_matrix: &Value) -> Self {
        let mut maps = Self::default();
        let Some(matrix) = site_matrix["sitematrix"].as_object() else {
            return maps;
        };
        for (id, data) in matrix {
            let sites = match id.as_str() {
                "count" => continue,
                "specials" => data.as_array(),
                _ => data["site"].as_array(),
            };
            let Some(sites) = sites else {
                continue;
            };
            for site in sites {
                // Skip closed or private sites
                if site["closed"].as_str().is_some() || site["private"].as_str().is_some() {
                    continue;
                }
                let (Some(dbname), Some(url)) = (site["dbname"].as_str(), site["url"].as_str())
                else {
                    continue;
                };
                // The API stores some dbnames with underscores where callers
                // use hyphens (`zh_classicalwiki` vs `zh-classicalwiki`), so
                // keys are normalised. First match in matrix order wins.
                maps.url_by_wiki
                    .entry(dbname.replace('_', "-"))
                    .or_insert_with(|| url.to_string());
                maps.wiki_by_url
                    .entry(url.replace('_', "-"))
                    .or_insert_with(|| dbname.to_string());
            }
        }
        maps
    }
}

/// A language of the site matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SiteMatrixLanguage {
    /// The language code, `de`.
    pub code: String,
    /// The language's name in itself (its autonym), `Deutsch`.
    pub name: String,
    /// The language's name in the API's user language (English by default),
    /// `German`.
    pub localname: String,
    /// Whether the language is written right to left.
    pub rtl: bool,
    /// The database names of the language's wikis (`dewiki`, `dewiktionary`,
    /// …), including closed ones.
    pub wikis: Vec<String>,
}

impl SiteMatrix {
    /// Loads the site matrix through `api`. The `Api`s this matrix builds
    /// later send `api`'s user agent.
    pub async fn new(api: &Api) -> Result<Self, SiteMatrixError> {
        let site_matrix = ActionApi::sitematrix().run(api).await?;
        Ok(Self {
            site_matrix,
            user_agent: Some(api.user_agent().to_string()),
            api_cache: Arc::default(),
            lookup: Arc::default(),
        })
    }

    /// Convert a vector of string tuples to a hashmap of String keys and values
    pub fn str_vec_to_hashmap(v: &[(&str, &str)]) -> HashMap<String, String> {
        v.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Get the URL for a wiki from a site matrix entry
    #[cfg(test)]
    fn get_url_for_wiki_from_site(&self, wiki: &str, site: &Value) -> Option<String> {
        self.get_value_from_site_matrix_entry(wiki, site, "dbname", "url")
    }

    /// Get the value for a key from a site matrix entry
    #[cfg(test)]
    fn get_value_from_site_matrix_entry(
        &self,
        value: &str,
        site: &Value,
        key_match: &str,
        key_return: &str,
    ) -> Option<String> {
        // Skip closed or private sites
        if site["closed"].as_str().is_some() || site["private"].as_str().is_some() {
            return None;
        }

        site[key_match]
            .as_str()
            .filter(|&site_value| {
                // Normalize underscores and hyphens for comparison: the SiteMatrix API stores
                // some dbnames with underscores where the wiki name uses hyphens, e.g.
                // "zh_classicalwiki" (API) vs "zh-classicalwiki" (caller), so we treat them
                // as equivalent. This does not affect URL-based lookups since URLs use hyphens
                // consistently.
                site_value.replace('_', "-") == value.replace('_', "-")
            })
            .and_then(|_| site[key_return].as_str().map(String::from))
    }

    /// Normalize a wiki name by stripping a spurious trailing "wiki" suffix that is sometimes
    /// appended to project names that already contain "wiki" in them.
    ///
    /// For example, PetScan and users sometimes specify `enwiktionarywiki` instead of the
    /// correct MediaWiki dbname `enwiktionary`. This function detects those cases and strips
    /// the extra "wiki" suffix, converting e.g.:
    /// - `enwiktionarywiki`  → `enwiktionary`
    /// - `enwikibookswiki`   → `enwikibooks`
    /// - `enwikiquotewiki`   → `enwikiquote`
    /// - `enwikinewswiki`    → `enwikinews`
    /// - `enwikisourcewiki`  → `enwikisource`
    /// - `enwikiversitywiki` → `enwikiversity`
    /// - `enwikivoyagewiki`  → `enwikivoyage`
    ///
    /// Names that are already correct (e.g. `enwiki`, `enwiktionary`) are returned unchanged.
    fn normalize_wiki_name(wiki: &str) -> Cow<'_, str> {
        const SUFFIXES_WITH_EXTRA_WIKI: &[&str] = &[
            "wiktionarywiki",
            "wikibookswiki",
            "wikiquotewiki",
            "wikinewswiki",
            "wikisourcewiki",
            "wikiversitywiki",
            "wikivoyagewiki",
        ];
        for suffix in SUFFIXES_WITH_EXTRA_WIKI {
            // Every suffix above ends in "wiki"; strip that trailing occurrence.
            // `strip_suffix` cannot panic, whereas slicing at `wiki.len() - 4`
            // would underflow on a short name and could land mid-character.
            if wiki.ends_with(suffix) {
                if let Some(stripped) = wiki.strip_suffix("wiki") {
                    return Cow::Owned(stripped.to_string());
                }
            }
        }
        // Common case: nothing to strip — borrow the original string without allocating.
        Cow::Borrowed(wiki)
    }

    /// Get the server URL for a wiki
    pub fn get_server_url_for_wiki(&self, wiki: &str) -> Result<String, SiteMatrixError> {
        // Normalize the wiki name first: strip any spurious trailing "wiki" suffix
        // that may have been appended to project names like "wiktionary", "wikibooks", etc.
        let wiki = &Self::normalize_wiki_name(wiki);

        // Handle special cases
        match wiki.replace('_', "-").as_str() {
            "be-taraskwiki" | "be-x-oldwiki" => {
                return Ok("https://be-tarask.wikipedia.org".to_string())
            }
            "metawiki" => return Ok("https://meta.wikimedia.org".to_string()),
            _ => {}
        }

        if self.site_matrix["sitematrix"].as_object().is_none() {
            return Err(SiteMatrixError::NotAnObject);
        }
        let keys = wiki.replace('_', "-");
        let maps = self
            .lookup
            .get_or_init(|| LookupMaps::from_site_matrix(&self.site_matrix));
        maps.url_by_wiki
            .get(&keys)
            .cloned()
            .ok_or_else(|| SiteMatrixError::UnknownWiki(wiki.to_string()))
    }

    /// Whether the language has a right-to-left writing direction in the site
    /// matrix.
    pub fn is_language_rtl(&self, language: &str) -> bool {
        let Some(obj) = self.site_matrix["sitematrix"].as_object() else {
            return false;
        };
        obj.iter().any(|(_id, data)| {
            matches!(
                (data["code"].as_str(), data["dir"].as_str()),
                (Some(lang), Some("rtl")) if lang == language
            )
        })
    }

    /// The wiki ID (e.g. `enwiki`) whose server URL matches `url`, normalizing
    /// `_` to `-`.
    pub fn get_wiki_for_server_url(&self, url: &str) -> Option<String> {
        self.site_matrix["sitematrix"].as_object()?;
        let key = url.replace('_', "-");
        let maps = self
            .lookup
            .get_or_init(|| LookupMaps::from_site_matrix(&self.site_matrix));
        maps.wiki_by_url.get(&key).cloned()
    }

    /// The Action API URL of a wiki: `https://en.wikipedia.org/w/api.php`.
    pub fn get_api_url_for_wiki(&self, wiki: &str) -> Result<String, SiteMatrixError> {
        Ok(self.get_server_url_for_wiki(wiki)? + "/w/api.php")
    }

    /// A fresh `Api` for a wiki, with the `mediawiki` crate's default client
    /// settings.
    pub async fn get_api_for_wiki(&self, wiki: &str) -> Result<Api, SiteMatrixError> {
        let api = Api::new(&self.get_api_url_for_wiki(wiki)?).await?;
        Ok(self.with_user_agent(api))
    }

    /// A fresh `Api` for a wiki whose HTTP client is built from `builder`
    /// (timeouts, compression, …).
    pub async fn get_api_for_wiki_with_builder(
        &self,
        wiki: &str,
        builder: wikibase::mediawiki::reqwest::ClientBuilder,
    ) -> Result<Api, SiteMatrixError> {
        let api = Api::new_from_builder(&self.get_api_url_for_wiki(wiki)?, builder).await?;
        Ok(self.with_user_agent(api))
    }

    /// An `Api` for a wiki, built on first request and cached; the cache is
    /// shared by all clones of this matrix.
    ///
    /// The `Api`s returned for a wiki share one HTTP client and its cookie
    /// jar, so they are for reading: logging in on one would log in all.
    pub async fn cached_api_for_wiki(&self, wiki: &str) -> Result<Api, SiteMatrixError> {
        if let Some(api) = self.api_cache.read().await.get(wiki) {
            return Ok(api.clone());
        }
        // Built without holding the lock, so a slow wiki does not hold up
        // the others; two first requests may both build one, which is
        // harmless.
        let api = self.get_api_for_wiki(wiki).await?;
        let mut cache = self.api_cache.write().await;
        Ok(cache.entry(wiki.to_string()).or_insert(api).clone())
    }

    /// The languages in the matrix, in its order.
    pub fn languages(&self) -> Vec<SiteMatrixLanguage> {
        let Some(matrix) = self.site_matrix["sitematrix"].as_object() else {
            return Vec::new();
        };
        let text = |entry: &Value, key: &str| entry[key].as_str().unwrap_or_default().to_string();
        matrix
            .iter()
            .filter(|(key, _)| key.as_str() != "count" && key.as_str() != "specials")
            .filter(|(_, entry)| entry["code"].is_string())
            .map(|(_, entry)| SiteMatrixLanguage {
                code: text(entry, "code"),
                name: text(entry, "name"),
                localname: text(entry, "localname"),
                rtl: entry["dir"].as_str() == Some("rtl"),
                wikis: entry["site"]
                    .as_array()
                    .map(|sites| {
                        sites
                            .iter()
                            .filter_map(|site| site["dbname"].as_str())
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// A site matrix from the JSON of an `action=sitematrix` response
    /// (`{"sitematrix": {…}}`), e.g. one cached on disk or a test fixture.
    /// The `Api`s it builds send `user_agent`, if given.
    pub fn from_value(site_matrix: Value, user_agent: Option<String>) -> Self {
        Self {
            site_matrix,
            user_agent,
            api_cache: Arc::default(),
            lookup: Arc::default(),
        }
    }

    fn with_user_agent(&self, mut api: Api) -> Api {
        if let Some(user_agent) = &self.user_agent {
            api.set_user_agent(user_agent);
        }
        api
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // normalize_wiki_name tests (offline, no network required)
    // -----------------------------------------------------------------------

    #[test]
    fn test_normalize_wiki_name_wiktionary() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwiktionarywiki"),
            "enwiktionary"
        );
        assert_eq!(
            SiteMatrix::normalize_wiki_name("dewiktionarywiki"),
            "dewiktionary"
        );
        assert_eq!(
            SiteMatrix::normalize_wiki_name("frwiktionarywiki"),
            "frwiktionary"
        );
    }

    #[test]
    fn test_normalize_wiki_name_wikibooks() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikibookswiki"),
            "enwikibooks"
        );
    }

    #[test]
    fn test_normalize_wiki_name_wikiquote() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikiquotewiki"),
            "enwikiquote"
        );
    }

    #[test]
    fn test_normalize_wiki_name_wikinews() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikinewswiki"),
            "enwikinews"
        );
    }

    #[test]
    fn test_normalize_wiki_name_wikisource() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikisourcewiki"),
            "enwikisource"
        );
    }

    #[test]
    fn test_normalize_wiki_name_wikiversity() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikiversitywiki"),
            "enwikiversity"
        );
    }

    #[test]
    fn test_normalize_wiki_name_wikivoyage() {
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikivoyagewiki"),
            "enwikivoyage"
        );
    }

    #[test]
    fn test_normalize_wiki_name_unchanged() {
        // Names that are already correct must pass through untouched
        assert_eq!(SiteMatrix::normalize_wiki_name("enwiki"), "enwiki");
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwiktionary"),
            "enwiktionary"
        );
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwikibooks"),
            "enwikibooks"
        );
        assert_eq!(
            SiteMatrix::normalize_wiki_name("wikidatawiki"),
            "wikidatawiki"
        );
        assert_eq!(SiteMatrix::normalize_wiki_name("metawiki"), "metawiki");
        assert_eq!(
            SiteMatrix::normalize_wiki_name("commonswiki"),
            "commonswiki"
        );
    }

    #[test]
    fn test_get_server_url_for_wiki_wiktionary_with_extra_wiki_suffix() {
        // Simulate what PetScan passes: "enwiktionarywiki" – the site matrix only
        // contains the correct dbname "enwiktionary", so normalize_wiki_name must
        // strip the trailing "wiki" before the lookup.
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "0": {
                        "code": "en",
                        "site": [
                            {
                                "url": "https://en.wikipedia.org",
                                "dbname": "enwiki",
                                "code": "wiki"
                            },
                            {
                                "url": "https://en.wiktionary.org",
                                "dbname": "enwiktionary",
                                "code": "wiktionary"
                            }
                        ]
                    },
                    "specials": []
                }
            }),
            ..Default::default()
        };
        // The "wrong" name with extra "wiki" suffix must resolve correctly
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwiktionarywiki")
                .unwrap(),
            "https://en.wiktionary.org"
        );
        // The correct dbname must still work
        assert_eq!(
            site_matrix.get_server_url_for_wiki("enwiktionary").unwrap(),
            "https://en.wiktionary.org"
        );
        // Wikipedia must still work
        assert_eq!(
            site_matrix.get_server_url_for_wiki("enwiki").unwrap(),
            "https://en.wikipedia.org"
        );
    }

    #[test]
    fn test_get_server_url_for_wiki_other_projects_with_extra_wiki_suffix() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "0": {
                        "code": "en",
                        "site": [
                            {"url": "https://en.wikibooks.org",   "dbname": "enwikibooks",   "code": "wikibooks"},
                            {"url": "https://en.wikiquote.org",   "dbname": "enwikiquote",   "code": "wikiquote"},
                            {"url": "https://en.wikinews.org",    "dbname": "enwikinews",    "code": "wikinews"},
                            {"url": "https://en.wikisource.org",  "dbname": "enwikisource",  "code": "wikisource"},
                            {"url": "https://en.wikiversity.org", "dbname": "enwikiversity", "code": "wikiversity"},
                            {"url": "https://en.wikivoyage.org",  "dbname": "enwikivoyage",  "code": "wikivoyage"}
                        ]
                    },
                    "specials": []
                }
            }),
            ..Default::default()
        };
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikibookswiki")
                .unwrap(),
            "https://en.wikibooks.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikiquotewiki")
                .unwrap(),
            "https://en.wikiquote.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikinewswiki")
                .unwrap(),
            "https://en.wikinews.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikisourcewiki")
                .unwrap(),
            "https://en.wikisource.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikiversitywiki")
                .unwrap(),
            "https://en.wikiversity.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikivoyagewiki")
                .unwrap(),
            "https://en.wikivoyage.org"
        );
    }

    // -----------------------------------------------------------------------
    // wiremock-backed end-to-end tests for SiteMatrix::new
    // -----------------------------------------------------------------------

    /// A canned sitematrix response that covers every wiki/language flavour
    /// the integration-style tests below exercise. Returning it from a single
    /// helper keeps the mocked corpus consistent across tests.
    fn fake_sitematrix_response() -> serde_json::Value {
        serde_json::json!({
            "batchcomplete": "",
            "sitematrix": {
                "count": 4,
                "0": {
                    "code": "en", "name": "English", "dir": "ltr",
                    "site": [
                        {"url": "https://en.wikipedia.org",   "dbname": "enwiki",         "code": "wiki"},
                        {"url": "https://en.wiktionary.org",  "dbname": "enwiktionary",   "code": "wiktionary"},
                        {"url": "https://en.wikibooks.org",   "dbname": "enwikibooks",    "code": "wikibooks"},
                        {"url": "https://en.wikiquote.org",   "dbname": "enwikiquote",    "code": "wikiquote"},
                        {"url": "https://en.wikinews.org",    "dbname": "enwikinews",     "code": "wikinews"},
                        {"url": "https://en.wikisource.org",  "dbname": "enwikisource",   "code": "wikisource"},
                        {"url": "https://en.wikiversity.org", "dbname": "enwikiversity",  "code": "wikiversity"},
                        {"url": "https://en.wikivoyage.org",  "dbname": "enwikivoyage",   "code": "wikivoyage"}
                    ]
                },
                "1": {
                    "code": "ar", "name": "Arabic", "dir": "rtl",
                    "site": [
                        {"url": "https://ar.wikipedia.org", "dbname": "arwiki", "code": "wiki"}
                    ]
                },
                "2": {
                    "code": "he", "name": "Hebrew", "dir": "rtl",
                    "site": [
                        {"url": "https://he.wikipedia.org", "dbname": "hewiki", "code": "wiki"}
                    ]
                },
                "3": {
                    "code": "de", "name": "German", "dir": "ltr",
                    "site": [
                        {"url": "https://de.wikipedia.org", "dbname": "dewiki", "code": "wiki"}
                    ]
                },
                "specials": [
                    {"url": "https://www.wikidata.org",  "dbname": "wikidatawiki"},
                    {"url": "https://meta.wikimedia.org","dbname": "metawiki"}
                ]
            }
        })
    }

    /// As above, but with the Chinese-variant wikis that store dbnames with
    /// underscores. Kept in its own fixture so the underscore/hyphen handling
    /// stays a focused assertion.
    fn fake_sitematrix_zh_response() -> serde_json::Value {
        serde_json::json!({
            "batchcomplete": "",
            "sitematrix": {
                "count": 3,
                "0": {
                    "code": "lzh",
                    "site": [{"url": "https://zh-classical.wikipedia.org", "dbname": "zh_classicalwiki"}]
                },
                "1": {
                    "code": "yue",
                    "site": [{"url": "https://zh-yue.wikipedia.org", "dbname": "zh_yuewiki"}]
                },
                "2": {
                    "code": "nan",
                    "site": [{"url": "https://zh-min-nan.wikipedia.org", "dbname": "zh_min_nanwiki"}]
                },
                "specials": []
            }
        })
    }

    async fn build_site_matrix(body: serde_json::Value) -> SiteMatrix {
        use crate::test_support::{api_url, mount_action, mount_siteinfo};
        use wiremock::MockServer;
        let server = MockServer::start().await;
        mount_siteinfo(&server).await;
        mount_action(&server, "sitematrix", body).await;
        let api = Api::new(&api_url(&server)).await.unwrap();
        SiteMatrix::new(&api).await.unwrap()
    }

    #[tokio::test]
    async fn test_site_matrix() {
        let site_matrix = build_site_matrix(fake_sitematrix_response()).await;
        assert_eq!(
            site_matrix.get_server_url_for_wiki("wikidatawiki").unwrap(),
            "https://www.wikidata.org"
        );
        assert_eq!(
            site_matrix.get_server_url_for_wiki("enwiki").unwrap(),
            "https://en.wikipedia.org".to_string()
        );
        assert_eq!(
            site_matrix.get_server_url_for_wiki("enwikisource").unwrap(),
            "https://en.wikisource.org"
        );
        assert!(site_matrix.get_server_url_for_wiki("shcswirk8d7g").is_err());
        // Wiktionary: both the correct dbname and the "extra wiki" variant must work
        assert_eq!(
            site_matrix.get_server_url_for_wiki("enwiktionary").unwrap(),
            "https://en.wiktionary.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwiktionarywiki")
                .unwrap(),
            "https://en.wiktionary.org"
        );
        // Other projects with the extra "wiki" suffix
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikibookswiki")
                .unwrap(),
            "https://en.wikibooks.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikiquotewiki")
                .unwrap(),
            "https://en.wikiquote.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikinewswiki")
                .unwrap(),
            "https://en.wikinews.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikisourcewiki")
                .unwrap(),
            "https://en.wikisource.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikiversitywiki")
                .unwrap(),
            "https://en.wikiversity.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("enwikivoyagewiki")
                .unwrap(),
            "https://en.wikivoyage.org"
        );
    }

    #[tokio::test]
    async fn is_language_rtl() {
        let site_matrix = build_site_matrix(fake_sitematrix_response()).await;
        assert!(!site_matrix.is_language_rtl("en"));
        assert!(site_matrix.is_language_rtl("ar"));
        assert!(!site_matrix.is_language_rtl("de"));
        assert!(site_matrix.is_language_rtl("he"));
    }

    #[test]
    fn test_str_vec_to_hashmap() {
        let v = vec![("a", "b"), ("c", "d")];
        let h = SiteMatrix::str_vec_to_hashmap(&v);
        assert_eq!(h.get("a"), Some(&"b".to_string()));
        assert_eq!(h.get("c"), Some(&"d".to_string()));
    }

    #[test]
    fn test_get_value_from_site_matrix_entry() {
        let site = serde_json::json!({
            "dbname": "wikidatawiki",
            "url": "https://www.wikidata.org",
            "closed": false,
            "private": false
        });
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({}),
            ..Default::default()
        };
        let url =
            site_matrix.get_value_from_site_matrix_entry("wikidatawiki", &site, "dbname", "url");
        assert_eq!(url, Some("https://www.wikidata.org".to_string()));
    }

    #[test]
    fn test_get_url_for_wiki_from_site() {
        let site = serde_json::json!({
            "dbname": "wikidatawiki",
            "url": "https://www.wikidata.org",
            "closed": false,
            "private": false
        });
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({}),
            ..Default::default()
        };
        let url = site_matrix.get_url_for_wiki_from_site("wikidatawiki", &site);
        assert_eq!(url, Some("https://www.wikidata.org".to_string()));
    }

    #[tokio::test]
    async fn test_site_matrix_zh_wikis() {
        let site_matrix = build_site_matrix(fake_sitematrix_zh_response()).await;
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("zh-classicalwiki")
                .unwrap(),
            "https://zh-classical.wikipedia.org"
        );
        assert_eq!(
            site_matrix.get_server_url_for_wiki("zh-yuewiki").unwrap(),
            "https://zh-yue.wikipedia.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("zh-min-nanwiki")
                .unwrap(),
            "https://zh-min-nan.wikipedia.org"
        );
    }

    #[test]
    fn test_get_server_url_for_wiki() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "specials": [
                        {
                            "dbname": "wikidatawiki",
                            "url": "https://www.wikidata.org",
                            "closed": false,
                            "private": false
                        }
                    ]
                }
            }),
            ..Default::default()
        };
        let url = site_matrix.get_server_url_for_wiki("wikidatawiki").unwrap();
        assert_eq!(url, "https://www.wikidata.org");
    }

    #[test]
    fn test_get_server_url_for_wiki_be_taraskwiki() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "specials": [
                        {
                            "dbname": "be-taraskwiki",
                            "url": "https://be-tarask.wikipedia.org",
                            "closed": false,
                            "private": false
                        }
                    ]
                }
            }),
            ..Default::default()
        };
        let url = site_matrix
            .get_server_url_for_wiki("be-taraskwiki")
            .unwrap();
        assert_eq!(url, "https://be-tarask.wikipedia.org");
    }

    #[test]
    fn test_get_server_url_for_wiki_metawiki() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "specials": [
                        {
                            "dbname": "metawiki",
                            "url": "https://meta.wikimedia.org",
                            "closed": false,
                            "private": false
                        }
                    ]
                }
            }),
            ..Default::default()
        };
        let url = site_matrix.get_server_url_for_wiki("metawiki").unwrap();
        assert_eq!(url, "https://meta.wikimedia.org");
    }

    #[test]
    fn test_get_server_url_for_wiki_underscore_dbname() {
        // The SiteMatrix API stores dbnames with underscores for wikis whose names use hyphens,
        // e.g. "zh_classicalwiki". The lookup must treat hyphens and underscores as equivalent.
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 3,
                    "197": {
                        "code": "lzh",
                        "site": [
                            {
                                "url": "https://zh-classical.wikipedia.org",
                                "dbname": "zh_classicalwiki"
                            }
                        ]
                    },
                    "225": {
                        "code": "nan",
                        "site": [
                            {
                                "url": "https://zh-min-nan.wikipedia.org",
                                "dbname": "zh_min_nanwiki"
                            }
                        ]
                    },
                    "361": {
                        "code": "yue",
                        "site": [
                            {
                                "url": "https://zh-yue.wikipedia.org",
                                "dbname": "zh_yuewiki"
                            }
                        ]
                    },
                    "specials": []
                }
            }),
            ..Default::default()
        };
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("zh-classicalwiki")
                .unwrap(),
            "https://zh-classical.wikipedia.org"
        );
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("zh-min-nanwiki")
                .unwrap(),
            "https://zh-min-nan.wikipedia.org"
        );
        assert_eq!(
            site_matrix.get_server_url_for_wiki("zh-yuewiki").unwrap(),
            "https://zh-yue.wikipedia.org"
        );
        // Also verify that lookup with underscores in the input works (the existing
        // replace('_', "-") at the start of get_server_url_for_wiki normalises those too).
        assert_eq!(
            site_matrix
                .get_server_url_for_wiki("zh_classicalwiki")
                .unwrap(),
            "https://zh-classical.wikipedia.org"
        );
    }

    #[test]
    fn test_get_server_url_for_wiki_not_found() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "specials": [
                        {
                            "dbname": "wikidatawiki",
                            "url": "https://www.wikidata.org",
                            "closed": false,
                            "private": false
                        }
                    ]
                }
            }),
            ..Default::default()
        };
        let url = site_matrix.get_server_url_for_wiki("notfoundwiki");
        assert!(url.is_err());
    }

    // ── get_wiki_for_server_url (reverse lookup, offline) ────────────────────

    fn fixture_site_matrix() -> SiteMatrix {
        SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 2,
                    "0": {
                        "code": "en",
                        "dir": "ltr",
                        "site": [
                            {"url": "https://en.wikipedia.org", "dbname": "enwiki", "code": "wiki"},
                            {"url": "https://en.wiktionary.org", "dbname": "enwiktionary", "code": "wiktionary"}
                        ]
                    },
                    "1": {
                        "code": "ar",
                        "dir": "rtl",
                        "site": [
                            {"url": "https://ar.wikipedia.org", "dbname": "arwiki", "code": "wiki"}
                        ]
                    },
                    "specials": [
                        {"url": "https://www.wikidata.org", "dbname": "wikidatawiki"},
                        {"url": "https://meta.wikimedia.org", "dbname": "metawiki"}
                    ]
                }
            }),
            ..Default::default()
        }
    }

    #[test]
    fn test_get_wiki_for_server_url_in_specials() {
        let site_matrix = fixture_site_matrix();
        assert_eq!(
            site_matrix.get_wiki_for_server_url("https://www.wikidata.org"),
            Some("wikidatawiki".to_string())
        );
    }

    #[test]
    fn test_get_wiki_for_server_url_in_regular_site() {
        let site_matrix = fixture_site_matrix();
        assert_eq!(
            site_matrix.get_wiki_for_server_url("https://en.wikipedia.org"),
            Some("enwiki".to_string())
        );
        assert_eq!(
            site_matrix.get_wiki_for_server_url("https://ar.wikipedia.org"),
            Some("arwiki".to_string())
        );
    }

    #[test]
    fn test_get_wiki_for_server_url_not_found() {
        let site_matrix = fixture_site_matrix();
        assert_eq!(
            site_matrix.get_wiki_for_server_url("https://no-such-site.example"),
            None
        );
    }

    #[test]
    fn test_get_wiki_for_server_url_skips_closed_sites() {
        // A site flagged "closed" must be skipped during the reverse lookup,
        // matching the behaviour of get_value_from_site_matrix_entry.
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "0": {
                        "code": "en",
                        "site": [
                            {"url": "https://example.org", "dbname": "examplewiki", "closed": "true"}
                        ]
                    },
                    "specials": []
                }
            }),
            ..Default::default()
        };
        assert_eq!(
            site_matrix.get_wiki_for_server_url("https://example.org"),
            None
        );
    }

    // ── is_language_rtl (offline) ────────────────────────────────────────────

    #[test]
    fn test_is_language_rtl_offline() {
        let site_matrix = fixture_site_matrix();
        assert!(site_matrix.is_language_rtl("ar"));
        assert!(!site_matrix.is_language_rtl("en"));
        // Languages absent from the matrix must return false, not panic.
        assert!(!site_matrix.is_language_rtl("xx"));
    }

    #[test]
    fn test_is_language_rtl_empty_matrix() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({}),
            ..Default::default()
        };
        // Without a "sitematrix" object the function returns false rather than panicking.
        assert!(!site_matrix.is_language_rtl("ar"));
    }

    #[tokio::test]
    async fn test_get_api_for_wiki_builds_api_from_matrix_url() {
        // get_api_for_wiki appends /w/api.php to the wiki's server URL and
        // constructs an Api against it. Point the matrix at the mock server so
        // the Api handshake resolves offline.
        use crate::test_support::mount_siteinfo;
        use wiremock::MockServer;

        let server = MockServer::start().await;
        mount_siteinfo(&server).await;

        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({
                "sitematrix": {
                    "count": 1,
                    "0": {
                        "code": "mock",
                        "site": [ { "dbname": "mockwiki", "url": server.uri(), "code": "wiki" } ]
                    }
                }
            }),
            ..Default::default()
        };

        let api = site_matrix.get_api_for_wiki("mockwiki").await.unwrap();
        assert_eq!(api.api_url(), &format!("{}/w/api.php", server.uri()));
    }

    #[tokio::test]
    async fn test_get_api_for_wiki_unknown_wiki_is_err() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({ "sitematrix": { "count": 0 } }),
            ..Default::default()
        };
        assert!(site_matrix.get_api_for_wiki("nosuchwiki").await.is_err());
    }
    #[test]
    fn test_normalize_wiki_name_never_panics_on_odd_input() {
        // The suffix strip used to slice at `len() - 4`, which would underflow on
        // a short name and could land mid-character on a multibyte one.
        assert_eq!(SiteMatrix::normalize_wiki_name(""), "");
        assert_eq!(SiteMatrix::normalize_wiki_name("wi"), "wi");
        assert_eq!(SiteMatrix::normalize_wiki_name("wiki"), "wiki");
        // Exactly one suffix, nothing before it.
        assert_eq!(
            SiteMatrix::normalize_wiki_name("wikibookswiki"),
            "wikibooks"
        );
        // Multibyte prefix.
        assert_eq!(
            SiteMatrix::normalize_wiki_name("日本語wiktionarywiki"),
            "日本語wiktionary"
        );
        // Names that need no change are returned untouched.
        assert_eq!(SiteMatrix::normalize_wiki_name("enwiki"), "enwiki");
        assert_eq!(
            SiteMatrix::normalize_wiki_name("enwiktionary"),
            "enwiktionary"
        );
    }

    #[test]
    fn test_languages() {
        let site_matrix = SiteMatrix {
            site_matrix: serde_json::json!({"sitematrix": {
                "count": 2,
                "0": {"code": "de", "name": "Deutsch", "localname": "German", "dir": "ltr", "site": [
                    {"url": "https://de.wikipedia.org", "dbname": "dewiki", "code": "wiki"},
                    {"url": "https://de.wikiversity.org", "dbname": "dewikiversity", "code": "wikiversity", "closed": ""}
                ]},
                "1": {"code": "ar", "name": "العربية", "localname": "Arabic", "dir": "rtl", "site": []},
                "specials": [{"url": "https://www.wikidata.org", "dbname": "wikidatawiki"}]
            }}),
            ..Default::default()
        };
        let languages = site_matrix.languages();
        assert_eq!(languages.len(), 2);
        let rebuilt = SiteMatrix::from_value(site_matrix.site_matrix.clone(), None);
        assert_eq!(rebuilt.languages().len(), 2);
        assert_eq!(languages[0].code, "de");
        assert_eq!(languages[0].name, "Deutsch");
        assert_eq!(languages[0].localname, "German");
        assert_eq!(languages[0].wikis, ["dewiki", "dewikiversity"]);
        assert!(!languages[0].rtl);
        assert!(languages[1].rtl);
        assert!(SiteMatrix::default().languages().is_empty());
    }

    #[test]
    fn test_get_api_url_for_wiki() {
        assert_eq!(
            fixture_site_matrix()
                .get_api_url_for_wiki("enwiki")
                .unwrap(),
            "https://en.wikipedia.org/w/api.php"
        );
        assert!(fixture_site_matrix()
            .get_api_url_for_wiki("xxwiki")
            .is_err());
    }

    /// A matrix whose `mockwiki` is served by `server`, loaded through an
    /// `Api` with a custom user agent.
    async fn mock_wiki_matrix(server: &wiremock::MockServer) -> SiteMatrix {
        use crate::test_support::{api_url, mount_action, mount_siteinfo};
        mount_siteinfo(server).await;
        mount_action(
            server,
            "sitematrix",
            serde_json::json!({"sitematrix": {
                "count": 1,
                "0": {"code": "mock", "site": [{"dbname": "mockwiki", "url": server.uri(), "code": "wiki"}]}
            }}),
        )
        .await;
        let mut api = Api::new(&api_url(server)).await.unwrap();
        api.set_user_agent("matrix-test/1.0");
        SiteMatrix::new(&api).await.unwrap()
    }

    #[tokio::test]
    async fn test_apis_inherit_the_user_agent() {
        let server = wiremock::MockServer::start().await;
        let site_matrix = mock_wiki_matrix(&server).await;
        let api = site_matrix.get_api_for_wiki("mockwiki").await.unwrap();
        assert_eq!(api.user_agent(), "matrix-test/1.0");
        let api = site_matrix
            .get_api_for_wiki_with_builder(
                "mockwiki",
                wikibase::mediawiki::reqwest::Client::builder(),
            )
            .await
            .unwrap();
        assert_eq!(api.user_agent(), "matrix-test/1.0");
    }

    #[tokio::test]
    async fn test_cached_api_is_shared_between_clones() {
        let server = wiremock::MockServer::start().await;
        let site_matrix = mock_wiki_matrix(&server).await;
        let requests = || async { server.received_requests().await.unwrap().len() };
        let before = requests().await;
        let api = site_matrix.cached_api_for_wiki("mockwiki").await.unwrap();
        assert_eq!(api.user_agent(), "matrix-test/1.0");
        let after_first = requests().await;
        assert_eq!(after_first, before + 1, "one siteinfo request");
        let clone = site_matrix.clone();
        clone.cached_api_for_wiki("mockwiki").await.unwrap();
        assert_eq!(requests().await, after_first, "served from the cache");
        assert!(site_matrix.cached_api_for_wiki("nosuchwiki").await.is_err());
    }
}
