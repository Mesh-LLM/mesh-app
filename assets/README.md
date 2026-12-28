# Mesh artwork

All files are made from the Mesh logo of Mesh-LLM/mesh-llm#3484: its source is
`mesh/docs/mesh-llm-lockup-black.svg` there, the mark and the wordmark in one
SVG. The wordmark is MESH with LLM as a superscript, without the mark, which the
panel already shows below it.

- `mesh-mark.a8` (256×256) and `mesh-wordmark.a8` are 8-bit alpha masks. The
  panel colours them itself, so one file serves light and dark, and no image
  decoder is needed.
- `mesh-tray-template.rgba` (32×32) is the mark alone: macOS draws its alpha as
  a menu-bar template.
- `mesh-tray.rgba` (32×32) is the mark on a dark tile, readable on both light
  and dark taskbars, for the other platforms.
- `Mesh.icns` is the macOS application icon, the same tile at 1024 px. It is
  copied into Contents/Resources before signing and referenced by
  CFBundleIconFile.
- `panel.png` is the picture in the main README: the panel on Windows, with
  sample numbers.
- `Mesh.ico` is the same tile at Windows sizes, for the panel window and its
  taskbar button.
