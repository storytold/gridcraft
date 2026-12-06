# Wingman in GridCraft

Enable **File → Options → Features → Show Wingman pane**. Open a workbook and select **Wingman** on the ribbon to chat about the sheet or selection.

From this app checkout, run `cargo build --release`. Cargo includes Wingman when `../craft-ai-integrations/integrations/wingman` is present; without it the same command builds the regular app. No feature flag, model server, or prebuilt Wingman binary is required to build.

The companion checkout contains this editor’s tool guide at `integrations/wingman/editors/gridcraft/docs/wingman.md`.
