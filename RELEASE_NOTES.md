# Lienzo 0.2.2

A small update for pasting.

## Fixes

- Pasted images appear in the part of the drawing you are looking at. They used
  to land in the top-left corner, even when it was scrolled out of view.
- A selection copied in Lienzo is pasted slightly offset from the original, so
  you can see it and drag it. Pasting again takes another step.

Layers, transparency, and crash recovery arrived in
[0.2.0](https://github.com/poncho-ajmv/Lienzo/releases/tag/v0.2.0).

## Packages

The packages for Windows x86_64, macOS ARM64, and Linux x86_64 are not
commercially signed, so macOS Gatekeeper or Windows SmartScreen may show a
warning. Use `SHA256SUMS.txt` to verify each download. Linux packages still
need validation on a real desktop distribution.
