//! Component contract resolution helpers.
//!
//! Inherent-impl extension methods on [`super::VerterLanguageServer`]
//! covering import-specifier resolution, child-component context
//! building, barrel re-export following, and template-contract
//! definition resolution (props, events, v-model, slots).
//!
//! The sibling lives as a private child module under `server/mod.rs` so it sees
//! the parent's private struct fields without visibility widening.

use tower_lsp_server::ls_types::{GotoDefinitionResponse, Hover, Location, Position, Range, Uri};
use verter_session::typeinfo::{TypeInfoQueryLevel, VueMacroSurfaceRequest};
use verter_session_query::analysis::component_contract::{self, ContractMember};
use verter_session_query::analysis::types::AnalyzedMacroKind;
use verter_type_expr::MemberVisibility;

use crate::documents::carrier_structure::project_carrier_blocks;
use crate::documents::line_index::LineIndex;
use crate::documents::uri_to_canonical_id;
use crate::features::hover;
use crate::type_provider::merge;

use super::handler_guard::block_in_place_if_available;
use super::server_utils::{
    component_import, exported_name, goto_response_from_locations,
    is_default_export_component_carrier, location_from_span, resolve_import_path,
};
use super::{ResolvedComponentDocument, VerterLanguageServer};

/// Build the canonical candidates for an imported component in semantic
/// authority order. The analysis snapshot records the resolution used to
/// compile the parent; a later workspace/provider state must not displace that
/// identity. Workspace resolution remains the recovery path for snapshots that
/// lack a resolved import, and lexical resolution is the final compatibility
/// fallback for not-yet-indexed relative files.
fn imported_component_canonical_candidates(
    parent_canonical_id: &str,
    parent_analysis: Option<&verter_session_query::analysis::file_analysis::FileAnalysisSnapshot>,
    import_source: &str,
    workspace_resolved: Option<String>,
) -> Vec<String> {
    let mut candidates = Vec::with_capacity(3);
    let mut push_unique = |candidate: String| {
        if !candidates.iter().any(|existing| existing == &candidate) {
            candidates.push(candidate);
        }
    };

    if let Some(resolved) = parent_analysis
        .and_then(|analysis| {
            analysis
                .imports
                .iter()
                .find(|import| import.source == import_source)
        })
        .and_then(|import| import.resolved_canonical_id.clone())
    {
        push_unique(resolved);
    }

    if let Some(resolved) = workspace_resolved {
        push_unique(resolved);
    }

    let lexical = if import_source.starts_with('.') {
        let parent_dir = parent_canonical_id
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .unwrap_or(parent_canonical_id);
        resolve_import_path(parent_dir, import_source)
    } else {
        import_source.to_string()
    };
    push_unique(lexical);

    candidates
}

impl VerterLanguageServer {
    /// Ensure a resolved component carrier is present and its analysis-facing
    /// compile has run. `ensure_compiled` is content/profile cached, so this is
    /// cheap on warm hovers while still making unopened imported carriers
    /// reliable.
    fn ensure_component_ready(
        &self,
        canonical_id: &str,
    ) -> Option<verter_session_query::analysis::file_analysis::FileAnalysisSnapshot> {
        let host = self.documents.host();
        if host.get_source(canonical_id).is_none() && !host.ensure_loaded(canonical_id) {
            return None;
        }

        if is_default_export_component_carrier(self.documents.language_classifier(), canonical_id) {
            let profile = self.documents.tsx_profile.read().clone();
            // ANALYSIS-facing side effect: this is intentionally the shared
            // compile path, which also leaves the exact carrier public API ready
            // for the hover builder. Main-less Svelte carriers may return a
            // missing-main result after publishing analysis, so read the
            // authoritative analysis store regardless of the return value.
            let _ = host.ensure_compiled(canonical_id, &profile);
        }

        host.get_analysis(canonical_id)
    }

    fn imported_component_export_name<'a>(
        parent_analysis: Option<
            &'a verter_session_query::analysis::file_analysis::FileAnalysisSnapshot,
        >,
        import_source: &str,
        local_binding_name: Option<&'a str>,
    ) -> Option<&'a str> {
        let local_binding_name = local_binding_name?;
        parent_analysis
            .and_then(|analysis| {
                analysis
                    .imports
                    .iter()
                    .filter(|import| import.source == import_source)
                    .flat_map(|import| &import.bindings)
                    .find(|binding| binding.name == local_binding_name)
            })
            .and_then(|binding| binding.imported_name.as_deref())
            .or(Some(local_binding_name))
    }

    /// Resolve one imported component identity through the single canonical
    /// candidate path shared by tag hovers, component usages, and import
    /// bindings.
    fn resolve_imported_component_canonical_id(
        &self,
        parent_uri: &Uri,
        parent_analysis: Option<
            &verter_session_query::analysis::file_analysis::FileAnalysisSnapshot,
        >,
        import_source: &str,
        local_binding_name: Option<&str>,
    ) -> Option<String> {
        let parent_canonical_id = uri_to_canonical_id(parent_uri);
        let workspace_resolved = match self
            .resolve_import_specifier_for_publication(&parent_canonical_id, import_source)
        {
            verter_workspace::ResolutionPublication::Admitted(admitted) => admitted.into_result(),
            verter_workspace::ResolutionPublication::Unretained(unretained) => {
                unretained.into_result()
            }
            verter_workspace::ResolutionPublication::Refused(_) => return None,
        };
        let candidates = imported_component_canonical_candidates(
            &parent_canonical_id,
            parent_analysis,
            import_source,
            workspace_resolved,
        );
        let export_name = Self::imported_component_export_name(
            parent_analysis,
            import_source,
            local_binding_name,
        );

        for candidate in candidates {
            if is_default_export_component_carrier(self.documents.language_classifier(), &candidate)
            {
                if self.ensure_component_ready(&candidate).is_some() {
                    return Some(candidate);
                }
                continue;
            }

            // Barrel export surfaces are populated by the shared host load.
            if self.documents.host().get_source(&candidate).is_none()
                && !self.documents.host().ensure_loaded(&candidate)
            {
                continue;
            }
            let Some(export_name) = export_name else {
                continue;
            };
            let Some((resolved_id, _, _, _)) =
                self.native_export_span_and_source(&candidate, export_name)
            else {
                continue;
            };
            if is_default_export_component_carrier(
                self.documents.language_classifier(),
                &resolved_id,
            ) && self.ensure_component_ready(&resolved_id).is_some()
            {
                return Some(resolved_id);
            }
        }

        None
    }

    /// Run `read` — several reads of one imported child — so that every value
    /// it returns describes ONE committed content of that child, and record
    /// that content hash as the request's dependency evidence.
    ///
    /// A monotonic source state is sampled on both sides of `read`, so even
    /// a source that changes and changes back cannot mix analysis and source.
    /// Final settlement uses content identity: an already coherent answer
    /// remains applicable after eviction and identical reload. A cold child is registered by the read itself, so a moved
    /// content is read once more at the content it settled on. Content that
    /// moves across that read too is a concurrent edit: the read yields
    /// nothing, and the request is marked unsettled so it answers
    /// `ContentModified` rather than without the child it asked about —
    /// whatever content the child ends at.
    pub(super) fn read_child_at_one_revision<T>(
        &self,
        child_canonical_id: &str,
        mut read: impl FnMut() -> Option<T>,
    ) -> Option<T> {
        let host = self.documents.host();
        let revision = || host.scheduler().capture_source_root();
        for _ in 0..2 {
            let before = revision();
            let value = read();
            #[cfg(test)]
            if value.is_some() {
                let hook = self.child_read_hook.lock().take();
                if let Some(mut hook) = hook {
                    hook();
                    *self.child_read_hook.lock() = Some(hook);
                }
            }
            let after = revision();
            if !before.is_exhausted()
                && !after.is_exhausted()
                && before.lookup(child_canonical_id) == after.lookup(child_canonical_id)
            {
                if let Some(at) = verter_session::CommittedSourceContent::at_source_root(
                    &after,
                    child_canonical_id,
                ) {
                    crate::documents::ForegroundRequest::bracket_dependency(child_canonical_id, at);
                }
                return value;
            }
        }
        crate::documents::ForegroundRequest::mark_dependency_unsettled();
        None
    }

    #[cfg(test)]
    pub(super) fn set_child_read_hook_for_test(&self, hook: Option<super::ChildReadHook>) {
        *self.child_read_hook.lock() = hook;
    }

    /// Read one native export through the host's coherent traversal, keeping
    /// every intermediate dependency until foreground settlement.
    pub(super) fn native_export_span_and_source(
        &self,
        canonical_id: &str,
        binding_name: &str,
    ) -> Option<(String, u32, u32, std::sync::Arc<str>)> {
        crate::documents::ForegroundRequest::pin_open_target(&self.documents, canonical_id);
        // A rejected attempt must not leave its content, closed target or
        // unsettled bit on the request: the retry reads the content the
        // child settled on, and only that attempt is evidence.
        let mut unsettled = false;
        let capture = self.read_child_at_one_revision(canonical_id, || {
            unsettled = false;
            match self
                .documents
                .host()
                .capture_export_span(canonical_id, binding_name)
            {
                verter_session::NativeExportRead::Captured(capture) => Some(capture),
                verter_session::NativeExportRead::Unavailable => None,
                verter_session::NativeExportRead::ContentModified => {
                    unsettled = true;
                    None
                }
            }
        });
        if unsettled {
            crate::documents::ForegroundRequest::mark_dependency_unsettled();
        }
        let capture = capture?;
        for (id, content) in &capture.dependencies {
            crate::documents::ForegroundRequest::bracket_source_state(id, *content);
        }
        let source = crate::documents::ForegroundRequest::host_target_source(
            &self.documents,
            &capture.canonical_id,
            capture.source,
            crate::documents::ClosedTargetAuthority::HostCommit,
        )?;
        Some((capture.canonical_id, capture.start, capture.end, source))
    }

    fn resolved_component_document(
        &self,
        child_canonical_id: &str,
    ) -> Option<ResolvedComponentDocument> {
        let (child_analysis, child_source) =
            self.read_child_at_one_revision(child_canonical_id, || {
                let analysis = self
                    .documents
                    .host()
                    .get_analysis(child_canonical_id)
                    .or_else(|| self.ensure_component_ready(child_canonical_id))?;
                let source = self.documents.host().get_source(child_canonical_id)?;
                Some((analysis, source))
            })?;
        let child_source = crate::documents::ForegroundRequest::host_target_source(
            &self.documents,
            child_canonical_id,
            child_source,
            crate::documents::ClosedTargetAuthority::HostCommit,
        )?;
        let child_line_index = LineIndex::new(&child_source, self.documents.encoding());
        let child_uri = crate::uri::path_to_file_uri(child_canonical_id)?;

        Some(ResolvedComponentDocument {
            uri: child_uri,
            analysis: child_analysis,
            line_index: child_line_index,
        })
    }

    pub(super) fn resolve_import_specifier_transient(
        &self,
        parent_canonical_id: &str,
        specifier: &str,
    ) -> Option<String> {
        self.documents
            .host()
            .resolve_import_transient(parent_canonical_id, specifier)
    }

    pub(super) fn resolve_import_specifier_for_publication(
        &self,
        parent_canonical_id: &str,
        specifier: &str,
    ) -> verter_workspace::ResolutionPublication<String> {
        self.documents
            .host()
            .resolve_for_persistent_state(
                parent_canonical_id,
                specifier,
                verter_session_query::resolution::ResolutionContext {
                    phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
                    kind: verter_session_query::resolution::ResolveRequestKind::EsmImport,
                },
            )
            .map_result(|resolved| resolved.source_id)
    }

    pub(super) fn component_import_binding_name(
        &self,
        analysis: &verter_session_query::analysis::file_analysis::FileAnalysisSnapshot,
        component: &verter_session_query::analysis::template::TemplateComponentUsage,
    ) -> Option<String> {
        component_import(analysis, component).map(|(_, binding)| binding.name.clone())
    }

    pub(super) fn resolve_component_document_for_usage(
        &self,
        parent_uri: &Uri,
        parent_analysis: &verter_session_query::analysis::file_analysis::FileAnalysisSnapshot,
        component: &verter_session_query::analysis::template::TemplateComponentUsage,
    ) -> Option<ResolvedComponentDocument> {
        let import_source = component.import_source.as_ref()?;
        let binding_name = self.component_import_binding_name(parent_analysis, component);
        let child_canonical_id = self.resolve_imported_component_canonical_id(
            parent_uri,
            Some(parent_analysis),
            import_source,
            binding_name.as_deref(),
        )?;

        self.resolved_component_document(&child_canonical_id)
    }

    pub(super) fn resolve_component_document_for_import_binding(
        &self,
        parent_uri: &Uri,
        parent_analysis: &verter_session_query::analysis::file_analysis::FileAnalysisSnapshot,
        import_source: &str,
        binding_name: &str,
    ) -> Option<ResolvedComponentDocument> {
        let child_canonical_id = self.resolve_imported_component_canonical_id(
            parent_uri,
            Some(parent_analysis),
            import_source,
            Some(binding_name),
        )?;

        self.resolved_component_document(&child_canonical_id)
    }

    pub(super) fn resolve_definition_path(
        &self,
        canonical_id: &str,
        specifier: &str,
    ) -> Option<String> {
        self.resolve_import_specifier_transient(canonical_id, specifier)
    }

    pub(super) fn resolve_precise_export_location(
        &self,
        target_canonical_id: &str,
        binding_name: &str,
    ) -> Option<Location> {
        let (resolved_id, start, end, target_source) =
            self.native_export_span_and_source(target_canonical_id, binding_name)?;
        let target_li = LineIndex::new(&target_source, self.position_encoding.read().clone());
        let start_pos = target_li.offset_to_position(start)?;
        let end_pos = target_li.offset_to_position(end)?;
        Some(Location {
            uri: merge::file_path_to_uri(&resolved_id)?,
            range: Range {
                start: start_pos,
                end: end_pos,
            },
        })
    }

    pub(super) fn resolve_template_identifier(
        &self,
        uri: &Uri,
        analysis: &verter_session_query::analysis::file_analysis::FileAnalysisSnapshot,
        line_index: &LineIndex,
        word: &str,
    ) -> Option<GotoDefinitionResponse> {
        for import in &analysis.imports {
            for binding in &import.bindings {
                if binding.name != word {
                    continue;
                }
                let exported = exported_name(binding);

                if let Some(canonical_id) = import.resolved_canonical_id.as_deref() {
                    if let Some(location) =
                        self.resolve_precise_export_location(canonical_id, exported)
                    {
                        return Some(GotoDefinitionResponse::Scalar(location));
                    }
                    if is_default_export_component_carrier(
                        self.documents.language_classifier(),
                        canonical_id,
                    ) {
                        if let Some(location) =
                            self.resolve_precise_export_location(canonical_id, "default")
                        {
                            return Some(GotoDefinitionResponse::Scalar(location));
                        }
                    }
                }

                if let Some(resolved) =
                    self.resolve_definition_path(&uri_to_canonical_id(uri), &import.source)
                {
                    if let Some(location) =
                        self.resolve_precise_export_location(&resolved, exported)
                    {
                        return Some(GotoDefinitionResponse::Scalar(location));
                    }
                    if is_default_export_component_carrier(
                        self.documents.language_classifier(),
                        &resolved,
                    ) {
                        if let Some(location) =
                            self.resolve_precise_export_location(&resolved, "default")
                        {
                            return Some(GotoDefinitionResponse::Scalar(location));
                        }
                    }
                }

                if let Some(location) = location_from_span(uri, line_index, binding.span) {
                    return Some(GotoDefinitionResponse::Scalar(location));
                }
            }
        }

        if let Some(binding) = analysis
            .bindings
            .iter()
            .find(|binding| binding.name == word)
        {
            if let Some(location) = location_from_span(uri, line_index, binding.span) {
                return Some(GotoDefinitionResponse::Scalar(location));
            }
        }

        for mac in analysis.macros.iter() {
            if let Some(prop_field) = mac.prop_fields.iter().find(|field| field.name == word) {
                if let Some(location) = location_from_span(uri, line_index, prop_field.span) {
                    return Some(GotoDefinitionResponse::Scalar(location));
                }
            }

            if mac.binding_name.as_deref() == Some(word) {
                if let Some(location) = location_from_span(uri, line_index, mac.span) {
                    return Some(GotoDefinitionResponse::Scalar(location));
                }
            }
        }

        None
    }

    /// Unified component contract resolution: props, events, v-model, slots.
    /// Runs BEFORE `definition_at_position` and returns `Some` if any contract
    /// surface was hit, or `None` to fall through to normal definition logic.
    ///
    /// Which member is meant, and where the child declares it, is
    /// [`component_contract`]'s answer. Navigation-only additions (the parent
    /// binding of a shorthand prop) stay here: they are NOT safe rename
    /// declarations.
    pub(super) fn try_component_contract_definition(
        &self,
        uri: &Uri,
        position: &Position,
    ) -> Option<GotoDefinitionResponse> {
        let doc = self.documents.get(uri)?;
        let analysis = self.documents.get_analysis(uri)?;
        let template = analysis.template.as_ref()?;
        let offset = doc.line_index.position_to_offset(position)?;
        if let Some(local) = component_contract::slot_local_at(template, offset) {
            return location_from_span(uri, &doc.line_index, local)
                .map(GotoDefinitionResponse::Scalar);
        }
        let used = component_contract::contract_use_at(template, offset)?;
        let child = self.resolve_component_document_for_usage(uri, &analysis, used.component)?;

        let mut locations = Vec::new();
        if let ContractMember::Prop {
            name,
            is_shorthand: true,
            ..
        } = &used.member
        {
            // A name the template declares hides the one of the script.
            let read = template
                .identifier_references
                .iter()
                .find(|read| (read.span.start..=read.span.end).contains(&offset));
            let name = read.map_or(name, |read| &read.name);
            let declared = match read.and_then(|read| read.declaration.as_ref()) {
                Some(declaration) => location_from_span(uri, &doc.line_index, declaration.span)
                    .map(GotoDefinitionResponse::Scalar),
                None => self.resolve_template_identifier(uri, &analysis, &doc.line_index, name),
            };
            match declared {
                Some(GotoDefinitionResponse::Scalar(loc)) => locations.push(loc),
                Some(GotoDefinitionResponse::Array(locs)) => locations.extend(locs),
                Some(GotoDefinitionResponse::Link(links)) => {
                    locations.extend(links.into_iter().map(|link| Location {
                        uri: link.target_uri,
                        range: link.target_selection_range,
                    }));
                }
                None => {}
            }
        }
        let in_child = |member: &ContractMember| -> Vec<_> {
            component_contract::declarations(&child.analysis, member)
                .into_iter()
                .filter_map(|span| location_from_span(&child.uri, &child.line_index, span))
                .collect()
        };
        let mut declared = in_child(&used.member);
        if declared.is_empty() {
            declared.extend(self.declared_by_a_resolved_type(&child, &used.member));
        }
        if declared.is_empty() {
            let meant = component_contract::slot_spelled_alike(&child.analysis, &used.member);
            declared.extend(meant.iter().flat_map(in_child));
        }
        locations.extend(declared);
        // Fail closed when the child declares no such member. A file-start
        // fallback would paint a Ctrl+hover underline for undeclared attribute
        // names (mis-mapped affordance).
        (!locations.is_empty()).then(|| goto_response_from_locations(locations))
    }

    /// Where the type of a macro of `child` declares `member`, for a type the
    /// child's own analysis does not list, such as an imported one.
    fn declared_by_a_resolved_type(
        &self,
        child: &ResolvedComponentDocument,
        member: &ContractMember,
    ) -> Option<Location> {
        let prop = |name: &str| self.resolved_member(child, AnalyzedMacroKind::DefineProps, name);
        let event = |name: &str| self.resolved_member(child, AnalyzedMacroKind::DefineEmits, name);
        match member {
            ContractMember::Prop { name, .. } => prop(name),
            // A listener is the property `onSave` for the event `save`.
            ContractMember::Event { name } => event(name).or_else(|| {
                component_contract::listener_prop_candidates(name)
                    .iter()
                    .find_map(|listener| prop(listener))
            }),
            ContractMember::Model { name } => {
                prop(name).or_else(|| event(&format!("update:{name}")))
            }
            ContractMember::Slot { name } => {
                self.resolved_member(child, AnalyzedMacroKind::DefineSlots, name)
            }
            ContractMember::SlotBinding { .. } => None,
        }
    }

    /// Where the type of the `kind` macro of `child` declares `name`.
    fn resolved_member(
        &self,
        child: &ResolvedComponentDocument,
        kind: AnalyzedMacroKind,
        name: &str,
    ) -> Option<Location> {
        let macros = child.analysis.macros.iter().enumerate();
        let (macro_index, _) = macros
            .filter(|(_, mac)| mac.kind == kind)
            .find(|(_, mac)| mac.is_type_based)?;
        let request = VueMacroSurfaceRequest {
            owner_canonical: uri_to_canonical_id(&child.uri).into(),
            macro_index,
            macro_kind: kind,
            root_identity: Default::default(),
            level: TypeInfoQueryLevel::FullMetadata,
        };
        let host = self.documents.host();
        let resolved = block_in_place_if_available(|| host.resolve_vue_macro_surface(&request));
        let resolved = resolved.ok()??;
        // An event can be a call signature as well, which is no member.
        let rows = (kind == AnalyzedMacroKind::DefineEmits)
            .then(|| block_in_place_if_available(|| host.vue_macro_dtos(&request)).ok())
            .flatten();
        let events = rows.iter().flat_map(|rows| rows.emit_fields());
        let events = events.map(|event| {
            let rank = component_contract::name_match_rank(name, &event.name)?;
            Some((rank, event.declaration.as_ref()?))
        });
        let members = resolved.surface.members.iter();
        let named = members
            .filter(|found| found.visibility == MemberVisibility::Public)
            .map(|found| {
                let rank = component_contract::name_match_rank(name, &found.published_name()?)?;
                Some((rank, found.name_span.as_ref()?))
            })
            .chain(events)
            .flatten()
            .min_by_key(|(rank, _)| *rank)?
            .1;
        let source = block_in_place_if_available(|| self.target_source(&named.file))?;
        let lines = LineIndex::new(&source, self.position_encoding.read().clone());
        location_from_span(&merge::file_path_to_uri(&named.file)?, &lines, named.span)
    }

    /// Resolve barrel-file export clicks to terminal target.
    ///
    /// When the cursor is on an `ExportSignature` that is a re-export
    /// (has `reexport_source`), follow the chain to the terminal declaration.
    pub(super) fn try_barrel_export_definition(
        &self,
        uri: &Uri,
        position: &Position,
    ) -> Option<GotoDefinitionResponse> {
        self.read_child_at_one_revision(&uri_to_canonical_id(uri), || {
            let doc = self.documents.get(uri)?;
            let analysis = self.documents.get_analysis(uri)?;
            let offset = doc.line_index.position_to_offset(position)?;

            let encoding = self.position_encoding.read().clone();
            let host = &self.documents.host();
            let canonical_id = uri_to_canonical_id(uri);

            for sig in analysis.export_signatures.iter() {
                // Only handle re-exports (has a source module)
                if sig.reexport_source.is_none() {
                    continue;
                }

                // Check if cursor is on the exported name span
                let on_exported = offset >= sig.span.start && offset < sig.span.end;

                // Check if cursor is on the local name span (for aliased re-exports)
                let on_local = sig
                    .local_span
                    .as_ref()
                    .is_some_and(|ls| offset >= ls.start && offset < ls.end);

                if !on_exported && !on_local {
                    continue;
                }

                // Determine the binding name to follow in the target module
                let binding_to_follow = if on_local {
                    // Clicking on local side (e.g., `default` in `export { default as Popup }`)
                    // Follow this local name in the target
                    sig.reexport_local.as_deref().unwrap_or(sig.name.as_str())
                } else {
                    // Clicking on exported side (e.g., `Overlay` in `export { default as Overlay }`)
                    // The name exported from this file; follow via get_export_span_follow_reexports
                    sig.name.as_str()
                };

                // Follow the re-export chain to the terminal
                let terminal = if on_local {
                    // For local side, resolve the source module first, then follow
                    let resolved =
                        host.resolve_import(&canonical_id, sig.reexport_source.as_ref()?)?;
                    let local_name = sig.reexport_local.as_deref().unwrap_or(sig.name.as_str());
                    self.native_export_span_and_source(&resolved, local_name)
                } else {
                    self.native_export_span_and_source(&canonical_id, binding_to_follow)
                };

                if let Some((resolved_id, start, end, target_source)) = terminal {
                    let target_li = LineIndex::new(&target_source, encoding);
                    let start_pos = target_li.offset_to_position(start)?;
                    let end_pos = target_li.offset_to_position(end)?;
                    let target_uri = merge::file_path_to_uri(&resolved_id)?;
                    return Some(GotoDefinitionResponse::Scalar(Location {
                        uri: target_uri,
                        range: Range {
                            start: start_pos,
                            end: end_pos,
                        },
                    }));
                }
            }

            None
        })
    }

    /// Canonicalize a raw type-provider path into the shared canonical-ID form
    /// before keying `host.get_analysis`. Delegates to the single owner
    /// (`verter_span::path`) so this lookup keys byte-identically to every other
    /// producer — the previous hand-rolled form omitted the `//?/` extended-
    /// prefix strip and the trailing-slash strip, so a Windows extended-prefix
    /// path missed the analysis cache. The leading `trim()` is retained because
    /// provider locations can carry surrounding whitespace.
    pub(super) fn canonicalize_provider_path(path: &str) -> String {
        verter_span::path::canonicalize_path(path.trim())
    }

    /// Resolve a raw type-provider location that lands on a barrel file to the terminal target.
    pub(super) fn resolve_barrel_type_provider_location(
        &self,
        path: &str,
        start: u32,
        end: u32,
    ) -> Option<Location> {
        self.read_child_at_one_revision(&Self::canonicalize_provider_path(path), || {
            let canonical = Self::canonicalize_provider_path(path);
            let host = &self.documents.host();
            let analysis = host.get_analysis(&canonical)?;
            let (sig, matched_local) = analysis.export_signatures.iter().find_map(|sig| {
                sig.reexport_source.as_ref()?;
                if sig.span.start <= start && end <= sig.span.end {
                    return Some((sig, false));
                }
                if let Some(local_span) = sig.local_span.as_ref() {
                    if local_span.start <= start && end <= local_span.end {
                        return Some((sig, true));
                    }
                }
                None
            })?;

            let (terminal_id, terminal_start, terminal_end, source) = if matched_local {
                let target = host.resolve_import(&canonical, sig.reexport_source.as_ref()?)?;
                let binding = sig.reexport_local.as_deref().unwrap_or(sig.name.as_str());
                self.native_export_span_and_source(&target, binding)?
            } else {
                self.native_export_span_and_source(&canonical, &sig.name)?
            };

            let line_index = LineIndex::new(&source, self.position_encoding.read().clone());
            let start_pos = line_index.offset_to_position(terminal_start)?;
            let end_pos = line_index.offset_to_position(terminal_end)?;
            let uri = merge::file_path_to_uri(&terminal_id)?;
            Some(Location {
                uri,
                range: Range {
                    start: start_pos,
                    end: end_pos,
                },
            })
        })
    }

    /// Resolve type provider definition results through barrel re-exports.
    ///
    /// When the type provider returns a location in a barrel file (`.ts`/`.js` with
    /// re-exports), resolve each location to the terminal declaration so the user
    /// doesn't land in the barrel file.
    pub(super) fn resolve_barrel_locations(
        &self,
        response: Option<GotoDefinitionResponse>,
    ) -> Option<GotoDefinitionResponse> {
        let response = response?;
        let encoding = self.position_encoding.read().clone();
        let host = &self.documents.host();

        let resolve_location = |loc: Location| -> Location {
            let mut observed_source: Option<std::sync::Arc<str>> = None;
            let resolved = self.read_child_at_one_revision(&uri_to_canonical_id(&loc.uri), || {
                observed_source = None;
                let canonical = uri_to_canonical_id(&loc.uri);
                // Check if this file has re-export signatures at the target position
                if let Some(analysis) = host.get_analysis(&canonical) {
                    // Find which export signature the target position falls within
                    if let Some(source) = host.get_source(&canonical) {
                        observed_source = Some(std::sync::Arc::clone(&source));
                        let target_li = LineIndex::new(&source, encoding.clone());
                        if let Some(offset) = target_li.position_to_offset(&loc.range.start) {
                            for sig in analysis.export_signatures.iter() {
                                if sig.reexport_source.is_none() {
                                    continue;
                                }
                                let on_sig = offset >= sig.span.start && offset < sig.span.end;
                                let on_local = sig
                                    .local_span
                                    .as_ref()
                                    .is_some_and(|ls| offset >= ls.start && offset < ls.end);
                                if !on_sig && !on_local {
                                    continue;
                                }
                                // Follow to terminal
                                if let Some(end_offset) =
                                    target_li.position_to_offset(&loc.range.end)
                                {
                                    if let Some(resolved) = self
                                        .resolve_barrel_type_provider_location(
                                            &canonical, offset, end_offset,
                                        )
                                    {
                                        return Some(resolved);
                                    }
                                }
                                break;
                            }
                        }
                    }
                }
                Some(loc.clone())
            });
            if let Some(source) = observed_source {
                let _ = crate::documents::ForegroundRequest::host_target_source(
                    &self.documents,
                    &uri_to_canonical_id(&loc.uri),
                    source,
                    crate::documents::ClosedTargetAuthority::HostCommit,
                );
            }
            resolved.unwrap_or(loc)
        };

        Some(match response {
            GotoDefinitionResponse::Scalar(loc) => {
                GotoDefinitionResponse::Scalar(resolve_location(loc))
            }
            GotoDefinitionResponse::Array(locs) => {
                GotoDefinitionResponse::Array(locs.into_iter().map(resolve_location).collect())
            }
            other => other,
        })
    }

    /// Resolve a child component with full context for cross-file editing.
    ///
    /// The parent's compiled import identity is authoritative. Workspace and
    /// lexical candidates are recovery paths only; barrel traversal resolves to
    /// the terminal framework carrier before source or analysis is read.
    pub(super) fn resolve_component_context(
        &self,
        parent_uri: &Uri,
        import_source: &str,
        component_name: Option<&str>,
    ) -> Option<crate::features::cross_file::ChildComponentContext> {
        let parent_analysis = self.documents.get_analysis(parent_uri);
        let child_canonical_id = self.resolve_imported_component_canonical_id(
            parent_uri,
            parent_analysis.as_ref(),
            import_source,
            component_name,
        )?;

        let (analysis, child_structure, inherited_attrs, fact_versions) = self
            .read_child_at_one_revision(&child_canonical_id, || {
                let analysis = self
                    .documents
                    .host()
                    .get_analysis(&child_canonical_id)
                    .or_else(|| self.ensure_component_ready(&child_canonical_id))?;
                let (structure, _) = self
                    .documents
                    .host()
                    .registered_file_structure_snapshot(&child_canonical_id)?;
                let (inherited_attrs, fact_versions) =
                    super::server_utils::resolved_fallthrough_attrs(
                        self.documents.host(),
                        &child_canonical_id,
                    );
                Some((analysis, structure, inherited_attrs, fact_versions))
            })?;
        crate::documents::ForegroundRequest::bracket_native_facts(&fact_versions);
        let child_source = crate::documents::ForegroundRequest::host_target_source(
            &self.documents,
            &child_canonical_id,
            std::sync::Arc::clone(child_structure.source().source_arc()),
            crate::documents::ClosedTargetAuthority::HostCommit,
        )?;
        let child_uri = crate::uri::path_to_file_uri(&child_canonical_id)?;
        let blocks = project_carrier_blocks(&child_structure);
        let line_index = LineIndex::new(&child_source, self.documents.encoding());

        Some(crate::features::cross_file::ChildComponentContext {
            canonical_id: child_canonical_id,
            uri: child_uri,
            source: child_source,
            analysis,
            inherited_attrs,
            blocks,
            line_index,
        })
    }

    pub(super) fn child_hover_for_target(
        &self,
        parent_uri: &Uri,
        target: &hover::ChildHoverTarget,
    ) -> Result<ChildHoverOutcome, verter_session::PublicApiProjectionError> {
        match target {
            hover::ChildHoverTarget::ComponentTag(target) => {
                let Some(child) = self.resolve_component_context(
                    parent_uri,
                    &target.import_source,
                    Some(&target.component_name),
                ) else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                let Some(projection) = self
                    .documents
                    .host()
                    .get_public_api_projection(&child.canonical_id)?
                else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                Ok(ChildHoverOutcome::Hover(
                    hover::build_child_component_hover(
                        &target.component_name,
                        &target.import_source,
                        &projection.contract,
                        &target.usage_props,
                    ),
                ))
            }
            hover::ChildHoverTarget::ImportBinding(target) => {
                let Some(parent_analysis) = self.documents.get_analysis(parent_uri) else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                let Some(child) = self.resolve_component_document_for_import_binding(
                    parent_uri,
                    &parent_analysis,
                    &target.import_source,
                    &target.binding_name,
                ) else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                let child_canonical_id = crate::documents::uri_to_canonical_id(&child.uri);
                let Some(projection) = self
                    .documents
                    .host()
                    .get_public_api_projection(&child_canonical_id)?
                else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                Ok(ChildHoverOutcome::Hover(
                    hover::build_child_component_hover(
                        &target.binding_name,
                        &target.import_source,
                        &projection.contract,
                        &[],
                    ),
                ))
            }
            hover::ChildHoverTarget::EventAttribute(target) => {
                let Some(child) =
                    self.resolve_component_context(parent_uri, &target.import_source, None)
                else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                // Public meaning crosses this boundary only as the structured
                // contract projected beside the declaration under one view.
                let Some(projection) = self
                    .documents
                    .host()
                    .get_public_api_projection(&child.canonical_id)?
                else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                Ok(
                    hover::build_child_event_hover(&target.vue_attr, &projection.contract)
                        .map(ChildHoverOutcome::Hover)
                        .unwrap_or(ChildHoverOutcome::SurfaceAvailableNoMatch),
                )
            }
            hover::ChildHoverTarget::SlotAttribute(target) => {
                let Some(child) =
                    self.resolve_component_context(parent_uri, &target.import_source, None)
                else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                let Some(projection) = self
                    .documents
                    .host()
                    .get_public_api_projection(&child.canonical_id)?
                else {
                    return Ok(ChildHoverOutcome::SurfaceUnavailable);
                };
                // Hover-boundary terminal demand, path-precise: deepen the
                // RANK-MATCHED slot's synthetic-carrier bindings only (other
                // slots never deepen), through the one sanctioned session
                // route. A binding that fails to deepen keeps its published
                // form — the typed refusal (fail-closed, never fabricated). An
                // unsettled view stops the loop: every remaining binding
                // keeps its published form rather than paying another
                // store-view handoff against the same churn.
                let mut deepened =
                    crate::features::hover_slot_deepen::SlotBindingDeepenView::default();
                for (binding_name, key) in
                    crate::features::hover_slot_deepen::matched_slot_carrier_bindings(
                        &projection.contract,
                        &target.slot_name,
                    )
                {
                    match self
                        .documents
                        .host()
                        .deepen_synthetic_slot_binding(&child.canonical_id, key)
                    {
                        Ok(Some(view)) => {
                            deepened.insert(std::sync::Arc::clone(binding_name), view);
                        }
                        Ok(None) => {}
                        Err(_unsettled) => break,
                    }
                }
                Ok(hover::build_child_slot_hover(
                    &target.vue_attr,
                    &target.slot_name,
                    &projection.contract,
                    &deepened,
                )
                .map(ChildHoverOutcome::Hover)
                .unwrap_or(ChildHoverOutcome::SurfaceAvailableNoMatch))
            }
        }
    }
}

/// Result of resolving a positively classified child-hover target.
///
/// The caller represents "not a child target" separately with `None`. Once a
/// target exists, this keeps a real hover, an authoritative no-match, and a
/// surface that cannot be read yet from collapsing into the same empty value.
#[derive(Debug)]
pub(super) enum ChildHoverOutcome {
    Hover(Hover),
    SurfaceAvailableNoMatch,
    SurfaceUnavailable,
}

#[cfg(test)]
mod canonicalize_provider_path_tests {
    use super::VerterLanguageServer;

    #[test]
    fn delegates_to_owner_strips_extended_prefix_and_trailing_slash() {
        // The hand-rolled body previously omitted the `//?/` extended-prefix strip
        // and the trailing-slash strip, so a Windows extended-prefix path keyed
        // `get_analysis` under `//?/D:/x/` and missed the cache. Delegating to
        // the owner produces the same `d:/x` every other producer keys on.
        assert_eq!(
            VerterLanguageServer::canonicalize_provider_path("  //?/D:/x/  "),
            "d:/x"
        );
        assert_ne!(
            VerterLanguageServer::canonicalize_provider_path("//?/D:/x/"),
            "//?/D:/x/"
        );
        // UNC extended prefix and backslash + drive-lower still handled.
        assert_eq!(
            VerterLanguageServer::canonicalize_provider_path("\\\\?\\UNC\\srv\\sh"),
            "//srv/sh"
        );
        // Plain Unix path passes through unchanged (trim still applied).
        assert_eq!(
            VerterLanguageServer::canonicalize_provider_path(" /a/b/c.ts "),
            "/a/b/c.ts"
        );
    }
}

#[cfg(test)]
mod imported_component_candidate_tests {
    use super::imported_component_canonical_candidates;
    use verter_session_query::analysis::types::AnalyzedImport;

    // @ai-generated - Verifies parent-analysis identity outranks mutable fallbacks.
    #[test]
    fn analysis_identity_precedes_competing_workspace_and_lexical_fallbacks() {
        let mut analysis =
            verter_session_query::analysis::file_analysis::FileAnalysisSnapshot::default();
        analysis.imports.push(AnalyzedImport {
            source: "../shared/DirectChild".to_string(),
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            is_type_only: false,
            bindings: Vec::new(),
            span: verter_span::Span::default(),
            resolved_canonical_id: Some("/workspace/src/shared/DirectChild.vue".to_string()),
        });

        let candidates = imported_component_canonical_candidates(
            "/workspace/src/feature/DirectParent.vue",
            Some(&analysis),
            "../shared/DirectChild",
            Some("/workspace/src/shared/DirectChild.vue.tsx".to_string()),
        );

        assert_eq!(
            candidates,
            vec![
                "/workspace/src/shared/DirectChild.vue".to_string(),
                "/workspace/src/shared/DirectChild.vue.tsx".to_string(),
                "/workspace/src/shared/DirectChild".to_string(),
            ],
            "the analysis-owned canonical import identity must survive later provider/workspace state",
        );
    }
}
