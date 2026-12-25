# Lienzo 0.2.0

A classic Paint alternative for Windows, macOS, and Linux, now with layers,
real transparency, and crash recovery.

## New

- **Layers:** add, duplicate, reorder, merge, hide, rename, and fade them. Save
  as `.lienzo` to keep them.
- **Transparency:** transparent images open, paste, and save with their holes.
- **Crash recovery:** unsaved work is copied every 15 seconds and offered again
  if Lienzo closes unexpectedly.
- **Open files from outside:** drop an image on the window, or use "Open with"
  on Windows and Linux.
- **Rotate a selection** to any angle with the round handle.
- Shapes are previewed with their real thickness, color, and fill.
- Open and save WebP, ICO, TGA, and PPM too.

## Fixes

- Saving as JPEG works. A failed save never damages the previous file.
- Rotate, crop, skew, and resize can be undone and redone.
- Free-form selection no longer affects pixels outside the outline.
- Photos open with the right orientation, and oversized images show a message
  instead of closing the app.

## Packages

The packages for Windows x86_64, macOS ARM64, and Linux x86_64 are not
commercially signed, so macOS Gatekeeper or Windows SmartScreen may show a
warning. Use `SHA256SUMS.txt` to verify each download. Linux packages still
need validation on a real desktop distribution.
