# Mesh desktop launcher - example app

Run [Mesh](https://github.com/Mesh-LLM/mesh-llm) from your menu bar or system tray.
No command line, no model setup.

## Note this is early access
Some features are still experimental or examples

<img width="420" alt="The Mesh panel on Windows: sharing, with Open chat and Stop sharing" src="assets/panel.png" />


- **Models set up automatically:** Mesh picks a model that fits your machine and downloads it on first use.
- **Chat:** open the Mesh chat in your browser with **Chat** in the panel or the tray menu.
  The smaller **Console** link opens the Mesh console.
- **Settings live in one panel:** the tray menu only shows status, **Settings…**, **Chat** and **Quit**.

## Public or private

- **Public** joins the open Mesh. Anyone can find it, and there's nothing to share.
- **Private** is your own Mesh. Others join with an invite: open **Settings…**, copy an
  invite and send the code; they paste it under **Join with an invite** in their panel.
  An invite works for 24 hours, as long as the computer that started the Mesh shares.
  It gives access to the whole private Mesh.
  It can be forwarded and can't be revoked, so share it only with people you trust.

## Get started

**[Download the latest macOS build (Apple Silicon)](https://github.com/Mesh-LLM/mesh-app/releases/download/dev-latest/Mesh-macos-arm64.dmg)**

**[Download the latest Windows build (x64, preview)](https://github.com/Mesh-LLM/mesh-app/releases/download/dev-latest/Mesh-windows-x64-UNSIGNED-setup.exe)**

On macOS, open the DMG, drag **Mesh.app** into **Applications**, and launch it.
Click the Mesh icon in the menu bar. The app is in preview, and Linux is experimental.

On Windows, open the setup program. It isn't signed yet, so you get a warning first:

- Edge holds the file back. Point at it in the downloads list, then choose **…**, **Keep**, the arrow
  next to **Delete**, and **Keep anyway**.
- With another browser, Windows stops it when you open it. Choose **More info**, then **Run anyway**.

A PC with Smart App Control turned on refuses it.
The first time you share, Mesh downloads the engine files your graphics card needs.
A published build asks GitHub once a day whether a newer one is out, and says so in Settings;
`MESH_LLM_NO_UPDATE_CHECK=1` turns that off.
On a connection that Windows marks as metered, it waits before it downloads a model.
Models go to `%LOCALAPPDATA%\huggingface\hub`, a folder that other programs use too, or to the one
you choose under **Advanced**. Removing Mesh keeps them, your settings, and the engine
files in `%LOCALAPPDATA%\mesh-llm`.

## Development

```sh
just build
just verify
just clean
```

See [PRODUCT.md](PRODUCT.md) and [DESIGN.md](DESIGN.md) for details.
