# Windows x64 portable updates

From the clone root, run PowerShell 7 in the Windows account that holds the fork signing key.
Use a new numeric version for every public release. Keep a separate copy of the previous
portable folder before testing a new version. Automatic rollback covers a failed swap or
failed launch. Arke removes the temporary backup after a successful restart.

```powershell
pwsh -NoProfile -File tools/arke-plus.ps1 -Version 0.14.2 -Notes docs/arke-plus-notes.md
```

For local checks only, append `-DebugBuild`. The script expects the default Cargo target
directory and a Windows x64 host. It reads a Windows DPAPI-protected minisign secret at
`%LOCALAPPDATA%\ArkePlus\Signing\update-key.dpapi`. Only the signing subprocess receives the
decrypted secret. The script checks the public key in the application and verifies both
signatures. A different Windows account or a missing key prevents signing.

The updater expects a GitHub release tagged `v<version>` in hugetoucan/Arke and six files
from `dist` for exactly that version. They are the executable, the notes, and the
`.sha256` and `.minisig` files for each. Building locally does not upload them. Use a
separate folder with the executable renamed to `arke.exe` and an empty `portable` marker
for first installation. Leave any existing installation in its own folder.
