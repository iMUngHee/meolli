# Assets

The project's identity: a small paper card, carrying lines of text and two buttons, travels along a dotted indigo path between two distant points, on warm-white paper with one muted teal accent.

| File | Use | Size |
| --- | --- | --- |
| `banner.png` | the banner at the top of the repository's `README.md` | 1500 × 500 |
| `icon.png` | the project's icon and the Discord bot avatar; its shapes stay inside the central circle the avatar is cropped to | 1024 × 1024 |

Setup gives Discord smaller versions, which `crates/discord/assets/` holds because the program carries them: `icon.png` (512 × 512), `banner.png` (1020 × 360, the illustration without the text, which the bot's name would repeat) and `faces/` (128 × 128), the card on eight background colours for the sessions' avatars.

The illustrations were generated with an image model; the banner's text was set in code.
