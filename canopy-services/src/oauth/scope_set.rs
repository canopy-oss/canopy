use super::OAuthError;

/// Deduplicated, ordered set of OAuth 2.1 scopes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeSet(Vec<String>);

impl ScopeSet {
    pub fn from_vec(scopes: Vec<String>) -> Self {
        let mut unique = Vec::with_capacity(scopes.len());

        for scope in scopes {
            if !unique.iter().any(|existing| existing == &scope) {
                unique.push(scope);
            }
        }

        Self(unique)
    }

    /// Parses an optional whitespace-delimited `scope` string, ensuring every requested scope
    /// is present in `allowed`. Falls back to `default` when `requested` is absent or blank.
    pub fn parse_subset(
        requested: Option<&str>,
        allowed: &[String],
        default: &[String],
    ) -> Result<Self, OAuthError> {
        let Some(raw) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(Self::from_vec(default.to_vec()));
        };

        let mut parsed = Vec::new();

        for scope in raw.split_whitespace() {
            if !allowed.iter().any(|candidate| candidate == scope) {
                return Err(OAuthError::InvalidScope);
            }

            if !parsed.iter().any(|existing| existing == scope) {
                parsed.push(scope.to_owned());
            }
        }

        if parsed.is_empty() {
            Ok(Self::from_vec(default.to_vec()))
        } else {
            Ok(Self(parsed))
        }
    }

    /// Returns a new `ScopeSet` containing only scopes present in both sets.
    pub fn intersect(&self, other: &Self) -> Self {
        let intersected = self
            .0
            .iter()
            .filter(|scope| other.0.iter().any(|candidate| candidate == *scope))
            .cloned()
            .collect();

        Self(intersected)
    }

    pub fn contains_all(&self, required: &[&str]) -> bool {
        required
            .iter()
            .all(|req| self.0.iter().any(|scope| scope == req))
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<String> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_of(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_subset_deduplicates_falls_back_to_default_and_rejects_unknown_scopes() {
        let allowed = vec_of(&["mcp:access", "mcp:read"]);
        let default = vec_of(&["mcp:access"]);

        let fallback = ScopeSet::parse_subset(None, &allowed, &default).unwrap();

        assert_eq!(fallback.as_slice(), &["mcp:access"]);

        let blank = ScopeSet::parse_subset(Some("   "), &allowed, &default).unwrap();

        assert_eq!(blank.as_slice(), &["mcp:access"]);

        let deduped =
            ScopeSet::parse_subset(Some("mcp:read mcp:access mcp:read"), &allowed, &default)
                .unwrap();

        assert_eq!(deduped.as_slice(), &["mcp:read", "mcp:access"]);

        assert!(matches!(
            ScopeSet::parse_subset(Some("mcp:access admin"), &allowed, &default),
            Err(OAuthError::InvalidScope)
        ));
    }

    #[test]
    fn intersect_and_contains_all_enforce_effective_permissions() {
        let token_scopes = ScopeSet::from_vec(vec_of(&["mcp:access", "extra:scope"]));
        let grant_scopes = ScopeSet::from_vec(vec_of(&["mcp:access", "mcp:read"]));
        let effective = token_scopes.intersect(&grant_scopes);

        assert_eq!(effective.as_slice(), &["mcp:access"]);
        assert!(effective.contains_all(&["mcp:access"]));
        assert!(!effective.contains_all(&["mcp:access", "mcp:read"]));
    }
}
