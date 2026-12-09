# Workbench sample pack

These small pixel textures were drawn procedurally for this repository. They
include no copied game or mod assets. Open **this folder** as a workspace.

- **lumen_lamp.png**: a 16 × 48 sheet with three source frames. Play source
  frames **0, 2, 1** for **2, 3, 2** ticks (seven ticks total).
- **phase_panel.png** and **phase_panel_match.png**: visually identical but one
  transparent texel has different hidden RGB. The first also has a PNG pixel
  density chunk. These are different files.
- **grid_probe.png**: an intentional single-pixel accent on a 2 × 2 grid. The
  evidence is at **(2, 4)**, width and height 2. It should be a suggestion,
  not an error or an automatic edit.

- **palette_probe.png**: a 2 × 6 sheet with three 2 × 2 source frames. The
  timeline plays source frames **0, 1, 0**; frame 2 is never played and uniquely
  contains green. The sheet includes equal RGB at different Alpha values and
  transparent texels with hidden RGB. See [the palette checks](../../docs/project-palette-v2.5.md).

The pack has no block or item registrations. It is a test/editor fixture, not a
Forge-rendered preview.
