//! The Vue functions the generated script calls, and what it calls them.
//!
//! A helper is imported as `_<name>`. The author may have given that name to
//! something else, and a call inside `setup()` or a second import of the name
//! would then mean the author's. Such a helper gets a name of its own.

use std::borrow::Cow;

#[derive(Default)]
pub struct VueHelpers<'alloc> {
    /// The text of the component's script blocks.
    scripts: [Option<&'alloc str>; 2],
    imports: Vec<&'static str>,
    renamed: Vec<(&'static str, String)>,
}

impl<'alloc> VueHelpers<'alloc> {
    pub(super) fn new(scripts: [Option<&'alloc str>; 2]) -> Self {
        Self {
            scripts,
            ..Self::default()
        }
    }

    /// Import `helper`, written with its `_`, and return the name to call it by.
    pub(super) fn local(&mut self, helper: &'static str) -> Cow<'static, str> {
        if let Some((_, local)) = self.renamed.iter().find(|(name, _)| *name == helper) {
            return Cow::Owned(local.clone());
        }
        if self.is_free(helper) {
            if !self.imports.contains(&helper) {
                self.imports.push(helper);
            }
            return Cow::Borrowed(helper);
        }
        let local = (1_u32..)
            .map(|number| format!("{helper}_{number}"))
            .find(|name| self.is_free(name))
            .expect("a text holds finitely many names");
        self.renamed.push((helper, local.clone()));
        Cow::Owned(local)
    }

    /// No name of the scripts is `name`: their text does not hold it at all.
    fn is_free(&self, name: &str) -> bool {
        !self
            .scripts
            .iter()
            .flatten()
            .any(|text| text.contains(name))
    }

    /// The helpers imported under their usual names.
    #[cfg(test)]
    pub fn imports(&self) -> &[&'static str] {
        &self.imports
    }

    pub(super) fn into_imports(self) -> Vec<&'static str> {
        self.imports
    }

    /// The import of the helpers with a name of their own.
    pub(super) fn renamed_import(&self, runtime_module: &str) -> Option<String> {
        if self.renamed.is_empty() {
            return None;
        }
        let names = self.renamed.iter().map(|(helper, local)| {
            let exported = helper.strip_prefix('_').unwrap_or(helper);
            format!("{exported} as {local}")
        });
        let names: Vec<_> = names.collect();
        Some(format!(
            "\nimport {{ {} }} from \"{runtime_module}\"\n",
            names.join(", ")
        ))
    }
}
