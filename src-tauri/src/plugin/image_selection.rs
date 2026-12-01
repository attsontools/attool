use super::http_service::NativeServiceError;
use std::{collections::HashMap, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SelectionScope {
    pub frame: String,
    pub generation: u64,
}
#[derive(Default)]
pub(super) struct ImageSelections {
    entries: HashMap<String, (SelectionScope, String, PathBuf)>,
}
impl ImageSelections {
    pub fn issue(
        &mut self,
        scope: SelectionScope,
        kind: &str,
        paths: Vec<PathBuf>,
    ) -> Result<Vec<String>, NativeServiceError> {
        if !matches!(kind, "file" | "directory" | "save")
            || paths.is_empty()
            || paths.len() > 64
            || self.entries.len() + paths.len() > 256
            || paths.iter().any(|p| !p.is_absolute())
        {
            return Err(invalid());
        }
        Ok(paths
            .into_iter()
            .map(|path| {
                let token = uuid::Uuid::new_v4().to_string();
                self.entries
                    .insert(token.clone(), (scope.clone(), kind.into(), path));
                token
            })
            .collect())
    }
    pub fn consume(
        &mut self,
        scope: &SelectionScope,
        fields: &[(String, Option<usize>, &'static str, String)],
    ) -> Result<Vec<PathBuf>, NativeServiceError> {
        let mut seen = std::collections::HashSet::new();
        for (_, _, kind, token) in fields {
            if !seen.insert(token)
                || self
                    .entries
                    .get(token)
                    .is_none_or(|(owner, actual, _)| owner != scope || actual != kind)
            {
                return Err(invalid());
            }
        }
        Ok(fields
            .iter()
            .map(|(_, _, _, token)| self.entries.remove(token).unwrap().2)
            .collect())
    }
    pub fn revoke_frame(&mut self, frame: &str) {
        self.entries.retain(|_, (scope, _, _)| scope.frame != frame);
    }
    pub fn revoke_generation(&mut self, generation: u64) {
        self.entries
            .retain(|_, (scope, _, _)| scope.generation > generation);
    }
}

fn invalid() -> NativeServiceError {
    NativeServiceError::new(
        "IMAGE_SELECTION_INVALID",
        "Image selection is invalid or consumed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope(frame: &str, generation: u64) -> SelectionScope {
        SelectionScope {
            frame: frame.into(),
            generation,
        }
    }
    fn field(
        token: &str,
        kind: &'static str,
    ) -> Vec<(String, Option<usize>, &'static str, String)> {
        vec![("inputToken".into(), None, kind, token.into())]
    }
    #[test]
    fn selection_tokens_are_scoped_typed_single_use_and_bounded() {
        let mut selections = ImageSelections::default();
        let owner = scope("frame-1", 1);
        let tokens = selections
            .issue(
                owner.clone(),
                "file",
                vec![PathBuf::from("/selected/image.png")],
            )
            .unwrap();
        let token = &tokens[0];
        assert!(!token.contains("selected"));
        assert!(selections
            .consume(&scope("frame-2", 1), &field(token, "file"))
            .is_err());
        assert!(selections
            .consume(&scope("frame-1", 2), &field(token, "file"))
            .is_err());
        assert!(selections.consume(&owner, &field(token, "save")).is_err());
        assert_eq!(
            selections.consume(&owner, &field(token, "file")).unwrap(),
            vec![PathBuf::from("/selected/image.png")]
        );
        assert!(selections.consume(&owner, &field(token, "file")).is_err());
        assert!(selections
            .issue(owner.clone(), "file", vec![PathBuf::from("/selected"); 65])
            .is_err());
        for _ in 0..4 {
            selections
                .issue(owner.clone(), "file", vec![PathBuf::from("/selected"); 64])
                .unwrap();
        }
        assert!(selections
            .issue(owner, "file", vec![PathBuf::from("/selected")])
            .is_err());
    }
    #[test]
    fn revocation_releases_capacity_and_preserves_other_live_scopes() {
        let mut selections = ImageSelections::default();
        let old = scope("old-frame", 1);
        let live = scope("live-frame", 2);
        let stale = selections
            .issue(old.clone(), "save", vec![PathBuf::from("/output")])
            .unwrap()
            .remove(0);
        let current = selections
            .issue(live.clone(), "save", vec![PathBuf::from("/output")])
            .unwrap()
            .remove(0);
        selections.revoke_generation(1);
        assert!(selections.consume(&old, &field(&stale, "save")).is_err());
        assert!(selections.consume(&live, &field(&current, "save")).is_ok());
        for _ in 0..4 {
            selections
                .issue(old.clone(), "file", vec![PathBuf::from("/input"); 64])
                .unwrap();
        }
        selections.revoke_frame("old-frame");
        assert!(selections
            .issue(live, "save", vec![PathBuf::from("/output")])
            .is_ok());
    }

    #[test]
    fn batch_consumption_is_atomic_and_rejects_duplicate_tokens() {
        let mut selections = ImageSelections::default();
        let owner = scope("frame", 1);
        let token = selections
            .issue(owner.clone(), "file", vec![PathBuf::from("/selected")])
            .unwrap()
            .remove(0);
        let mut fields = field(&token, "file");
        fields.extend(field("unknown", "file"));
        assert!(selections.consume(&owner, &fields).is_err());
        assert!(selections
            .consume(
                &owner,
                &[
                    field(&token, "file")[0].clone(),
                    field(&token, "file")[0].clone()
                ]
            )
            .is_err());
        assert_eq!(
            selections.consume(&owner, &field(&token, "file")).unwrap(),
            vec![PathBuf::from("/selected")]
        );
    }
}
