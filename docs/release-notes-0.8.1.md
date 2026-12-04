SubCraft 0.8.1.

- **Faster**: Render mode is fast again on integrated and low-end GPUs, and painting on low layers in big stacks is much faster.
- **Pen tablets on Windows**: pressure works with Windows Ink off (Wintab), the pen's side buttons work with Windows Ink on, and Settings > General > Tablet input picks the API.
- **Layers panel**: shows how many layers and folders the texture set has.
- **Fix**: a DX12 driver reset shows the restart-in-safe-mode dialog instead of crashing (issue #786).

0.8.1 uses the same project format as 0.8.0.

Full details: [CHANGELOG.md](https://github.com/Aalzard/subcraft/blob/main/CHANGELOG.md).

**Windows build is not code-signed.** SmartScreen may warn on first run: choose More info, then Run anyway. Check the download against `SHA256SUMS.txt`.

**Files:** Windows installer (`SubCraft-0.8.1-setup.exe`), portable zip, Linux x86_64 tarball, AppImage and Flatpak (Linux builds are run by CI with `--version`, not opened by hand), and checksums.
