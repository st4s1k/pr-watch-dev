---
name: every-destructive-button-looks-like-power-while-it
date: 2026-10-03
section: product
state: in force
---

# Every destructive button uses red fill and border, while top-bar Power stays neutral until hovered (2026-12-31).

Was: Every destructive button looked like Power while it ran, with red words, fill, and border.

One rule,
`button.danger` in common.css; the power button carries that class. Link buttons and the panel's question rows keep
their own look.
Why: on the Shut down dialog's button, the maintainer asked to match the style of the power off button.

Then (2026-12-31): top-bar Power stays neutral at rest and turns red on hover. Danger buttons in dialogs keep their red fill and red border. Why: on 2026-12-31, the maintainer asked to keep top-bar Power calm at rest so alerts stand out.
