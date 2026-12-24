# Third-party notices

## zapret2-gui upstream (MIT)

This project is an independent fork published as
[xrerobus/zapret2-tailscale](https://github.com/xrerobus/zapret2-tailscale)
of [mqclass/zapret2-gui](https://github.com/mqclass/zapret2-gui).

- Original work: Copyright (c) 2026 zapret2-gui Contributors.
- License: MIT. The original license text is kept unchanged in the repository
  root (`LICENSE`) and is included in the application package.
- The fork is not affiliated with, sponsored or endorsed by the upstream
  author or contributors. Upstream issues, releases and support channels
  belong to the upstream project; report fork-specific problems in the fork's
  issue tracker.

Changes made by this fork include: the integrated Tailscale tab and official
client controls, the exit-node guard that pauses and resumes zapret, the
Tailscale and fork auto-update flows, the combined Windows installer, and the
fork's metadata, documentation and updater endpoints.

## Tailscale

The Windows installer bundles the official Tailscale MSI
(`tailscale-setup-<version>-amd64.msi`) and the application drives the official
`tailscale.exe` / `tailscaled.exe` binaries. Tailscale is not modified.

- Copyright (c) 2020 Tailscale Inc & contributors.
- License: BSD 3-Clause. Full text is shipped in
  `licenses/Tailscale-LICENSE.txt` and reproduced below.
- Additional IP Rights Grant (Patents): shipped in
  `licenses/Tailscale-PATENTS.txt`.
- Sources: https://github.com/tailscale/tailscale
- Downloads: https://pkgs.tailscale.com/stable/

Tailscale and the Tailscale logo are trademarks of Tailscale Inc. This fork is
an independent project, not affiliated with, sponsored or endorsed by
Tailscale Inc.; the name is used only to identify the integrated official
client. No Tailscale logo is used by this project.

```
BSD 3-Clause License

Copyright (c) 2020 Tailscale Inc & contributors.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

The Tailscale MSI and the application's own updater both verify the
Authenticode signature (publisher `Tailscale Inc.`) before installing an
update.

## WinDivert (hidden driver / Monkey)

The hidden-driver (Monkey) mode ships a modified WinDivert DLL.
WinDivert is Copyright (C) Basil S. Hollis and contributors, dual-licensed
under the GNU Lesser General Public License v3 or the GNU General Public
License v2, at your choice.

- Upstream sources: https://github.com/basil00/WinDivert - tag v2.2.2,
  commit 1789526ecfb9ff5397c94f9f54c1a3dc2fb60440 (the same version as
  the stock driver shipped in this project).
- Our modification: scripts/windivert-monkey.patch - renames the driver
  service to "Monkey" and the driver file to Monkey64.sys; the device
  object name (\\.\WinDivert) is unchanged, because the stock driver
  creates it. Modified 2026-11-17 by the zapret2-gui project. The
  modified DLL is built from the upstream sources plus this patch by
  scripts/setup_binaries.ps1 - no modified binary is downloaded from
  anywhere.
- The Monkey64.sys file is the UNMODIFIED stock WinDivert 2.2.2 driver,
  copied from the official zapret2 release and renamed; its signature
  stays valid because Authenticode signs content, not the file name.

The full LGPLv3 text ships with the WinDivert sources:
https://github.com/basil00/WinDivert/blob/master/LICENSE
