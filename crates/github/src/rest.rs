//! REST requests: Actions re-run and cancel, and reads of workflow runs. Other
//! reads go through GraphQL.

use crate::{rate_limit::Api, GitHubClient, GitHubError, GitHubToken};
use reqwest::header::ACCEPT;

impl GitHubClient {
    /// `segments` are percent-encoded individually, so owner, repository and
    /// ref names can never change the path structure.
    fn rest_url(&self, segments: &[&str], query: &[(&str, &str)]) -> Result<url::Url, GitHubError> {
        let mut url = self.base_url.clone();
        url.path_segments_mut()
            .map_err(|()| GitHubError::InvalidInput {
                message: "GitHub API base URL cannot carry a path".into(),
            })?
            .pop_if_empty()
            .extend(segments);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    /// GET of the media type `accept`.
    pub(crate) async fn rest_get(
        &self,
        token: &GitHubToken,
        segments: &[&str],
        query: &[(&str, &str)],
        accept: &str,
    ) -> Result<Vec<u8>, GitHubError> {
        let request = self
            .http
            .get(self.rest_url(segments, query)?)
            .header(ACCEPT, accept);
        let (body, _) = self.send(token, Api::Rest, request).await?;
        Ok(body)
    }

    /// POST without a body; any 2xx counts as accepted.
    pub(crate) async fn rest_post_empty(
        &self,
        token: &GitHubToken,
        segments: &[&str],
    ) -> Result<(), GitHubError> {
        let url = self.rest_url(segments, &[])?;
        self.send(token, Api::Rest, self.http.post(url)).await?;
        Ok(())
    }
}
