//! Protocol-agnostic page interaction for browse: frames and out-of-process iframes, browse's isolated world per
//! frame with Playwright's InjectedScript, snapshot refs, actionability, human-like input, navigation, dialogs,
//! uploads, emulation, challenge detection and WebMCP.
//!
//! Programs strictly against `browse_core::TabDriver` and `browse_core::Browser`, with no direct protocol
//! dependencies.

mod actions;
mod aftermath;
pub mod challenge;
mod emulate;
mod eval;
pub mod human;
pub mod input;
mod navigation;
pub mod page;
mod schemas;
mod scripts;
mod settle;
pub mod snapshot;
pub mod state;
pub mod target;
mod tools;
mod upload;
mod webmcp;

pub use page::{Element, TabPage};
pub use tools::tools;

/// Page tools for an embedder-owned tab. Tab discovery, navigation, screenshots
/// and sign-in handoff are owned by the embedder. No script execution, local file
/// upload or arbitrary site tool invocation is registered here.
pub fn managed_tools() -> Vec<Arc<dyn browse_core::Tool>> {
    tools()
        .into_iter()
        .filter(|tool| matches!(tool.spec().name.as_str(),
            "snapshot" | "click" | "fill" | "type" | "press" | "select" |
            "hover" | "drag" | "scroll" | "wait_for"))
        .collect()
}

#[cfg(test)]
mod managed_tests {
    #[test]
    fn managed_tools_are_limited_to_observation_and_page_input() {
        let names = super::managed_tools().into_iter().map(|tool| tool.spec().name).collect::<Vec<_>>();
        assert_eq!(names, ["snapshot", "click", "fill", "type", "press", "select", "hover", "drag", "scroll", "wait_for"]);
    }
}

use std::sync::Arc;
use std::time::Duration;

use browse_core::{TabId, ToolContext};

/// For other crates (screenshots with ref labels, element screenshots): the tab page and an element for a snapshot
/// ref (of the tab's latest snapshot) or selector, resolved exactly as the page tools resolve it.
pub async fn resolve_element(ctx: &ToolContext, tab: TabId, reference: Option<&str>, selector: Option<&str>, timeout: Duration) -> anyhow::Result<(Arc<TabPage>, Element, String)> {
    let tab_state = state::tab(ctx, tab).await?;
    let page = tab_state.page(ctx).await?;
    let spec = match (reference, selector) {
        (Some(r), _) => target::Spec::Ref(r.to_string()),
        (None, Some(s)) => target::Spec::Selector(s.to_string()),
        (None, None) => anyhow::bail!("pass a ref or a selector"),
    };
    let resolved = target::resolve(&page, &tab_state, &spec, target::ResolveOptions { timeout, act: false }).await?;
    Ok((page, resolved.element, resolved.label))
}

/// Read bounded rendered table text, including below the fold, from the managed
/// tab's current main document. The script is fixed and takes no agent input.
pub async fn managed_tables(ctx: &ToolContext, tab: TabId) -> anyhow::Result<serde_json::Value> {
    let state = state::tab(ctx, tab).await?;
    let page = state.page(ctx).await?;
    page.call_helpers_fn(
        &page.main_frame(), include_str!("../js/managed-tables.js"), &[], false, false,
    ).await
}

/// The refs of the tab's latest compact snapshot: id, role and accessible name.
pub async fn snapshot_refs(ctx: &ToolContext, tab: TabId) -> anyhow::Result<Vec<(String, String, Option<String>)>> {
    let tab_state = state::tab(ctx, tab).await?;
    let refs = tab_state.refs.lock().unwrap();
    let mut list: Vec<(String, String, Option<String>)> = refs.selectors.iter().map(|(id, t)| (id.clone(), t.role.clone(), t.name.clone())).collect();
    list.sort_by_key(|(id, _, _)| id.trim_start_matches('e').parse::<u64>().unwrap_or(0));
    Ok(list)
}
