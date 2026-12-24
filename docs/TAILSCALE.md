# Tailscale integration

This fork bundles the official Tailscale client (`tailscale.exe`, `tailscaled.exe`)
with zapret2-gui. The **Tailscale** tab drives the official CLI; nothing from
Tailscale is reimplemented or modified.

## Tab features

- Status: backend state, hostname, DNS name, tailnet, MagicDNS, IPs, version,
  health warnings, peers.
- Connect / disconnect (`tailscale up` / `tailscale down`), logout with
  confirmation, and one-click opening of the login URL or the admin console.
- Exit node: pick any advertised exit node or clear it.
- Preferences: exit-node allow-LAN access, advertise exit node, advertise routes
  (CIDR list), accept routes, accept DNS, SSH, shields up, unattended mode.
- Tailscale self-update: check, install, and an auto-update toggle.
- Buttons to open the official Tailscale tray client and admin console for rare
  features (Serve, Funnel, Taildrop, SSH terminal).

The tab is read-only when Tailscale is not installed and shows a link to
`tailscale.com/download`.

## Exit-node guard

While a Tailscale exit node is active, zapret would route its own traffic in a
loop, so the service-level guard pauses zapret automatically.

- The guard runs in the service (`zapret2-svc`) and in the desktop supervisor,
  so it keeps working when the window is closed.
- When an exit node becomes active and zapret was running, zapret is paused and
  the preset is remembered.
- When the exit node is cleared, the guard waits for two stable inactive polls
  (plus a 30 s grace period after Tailscale reports an error or the service is
  down) and then resumes the same preset if the guard paused it.
- Manual start while an exit node is active is rejected with
  `EXIT_NODE_ACTIVE`.
- A failed resume stays pending and is retried on the next poll.
- Status errors never change the pause state; a stopped Tailscale service only
  releases the pause after 30 continuous seconds.
- When the user picks an exit node while zapret is running, the UI pauses
  zapret first and waits for the exit node to show up in `tailscale status`
  before treating later inactive polls as "exit node cleared".

## Updates

- The app update checks `https://github.com/xrerobus/zapret2-tailscale` releases
  (SHA-256 verified ZIP updater, profiles and settings preserved).
- Tailscale updates are downloaded from `https://pkgs.tailscale.com/stable/`,
  verified with Authenticode (`Tailscale Inc.`), installed silently with
  `msiexec /qn /norestart`, and then the app disables Tailscale's own updater
  again (`tailscale set --auto-update=false --update-check=false`).
- Tailscale's built-in auto-update and update checks are disabled by the
  installer and after every Tailscale update.
- Auto-check runs at most once every 24 hours when the Tailscale auto-update
  toggle is enabled.

## License and trademarks

Tailscale is licensed under BSD 3-Clause, Copyright (c) 2020 Tailscale Inc
& contributors. The full license and patent grant ship with the app in
`licenses/Tailscale-LICENSE.txt` and `licenses/Tailscale-PATENTS.txt`; see also
`docs/THIRD_PARTY_NOTICES.md`.

Tailscale and the Tailscale logo are trademarks of Tailscale Inc. This fork is
an independent project, not affiliated with, sponsored or endorsed by
Tailscale Inc., and uses no Tailscale logo.
