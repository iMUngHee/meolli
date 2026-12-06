//! The Discord catalog through the agent tooling: pruned of `File`, which the renderer does
//! not render yet (`docs/discord/renderer.md`, "`File` rendering"), it makes a prompt that
//! never mentions the component, the same each time.

use meolli_agent::{Transformer, prompt_snippet, transform};
use meolli_discord_render::catalog;

#[test]
fn the_discord_prompt_leaves_out_file_and_is_stable() {
    let full = catalog();
    let kept: Vec<String> = full
        .components()
        .keys()
        .filter(|name| name.as_str() != "File")
        .cloned()
        .collect();
    let pruned = transform(&full, &[Transformer::Components(kept.clone())]).unwrap();
    assert_eq!(
        pruned.components().keys().cloned().collect::<Vec<_>>(),
        kept
    );
    let snippet = prompt_snippet(std::slice::from_ref(&pruned), &[], None).unwrap();
    assert!(
        !snippet.contains(r#""File":{"#),
        "the File component is in the catalog block"
    );
    assert!(
        !snippet.contains("#/components/File\""),
        "anyComponent still lists File"
    );
    assert!(snippet.contains(r#""FileUpload":{"#));
    assert_eq!(snippet, prompt_snippet(&[pruned], &[], None).unwrap());
}
