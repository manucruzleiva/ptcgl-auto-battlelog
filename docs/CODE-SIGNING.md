# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by
[SignPath Foundation](https://signpath.org/).

Released Windows executables (`PtcglAutoBattleLog.exe`, also inside
`PtcglAutoBattleLog-portable.zip`) are signed once SignPath Foundation accepts the project; until
then releases say they are unsigned. Only files built from this repository's source by
[`release.yml`](../.github/workflows/release.yml) on GitHub Actions are submitted for signing; nothing
built on a personal computer is signed. Third-party files keep their own signatures or none
(BepInEx and Doorstop, embedded in the exe, are not re-signed as ours).

## Team roles

| Role | Members |
|---|---|
| Committers and reviewers | [manucruzleiva](https://github.com/manucruzleiva) |
| Approvers | [manucruzleiva](https://github.com/manucruzleiva) |

Every release is approved by hand in SignPath before it is signed. All members use multi-factor
authentication on GitHub and SignPath.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it:

- **Updates**: it reads `update.json` from this repository's GitHub releases to check for new
  versions.
- **tcgkb**: only after you sign in to [tcgkb](https://tcgkb.app), it uploads your battle logs to
  your tcgkb account ([docs/TCGKB-API.md](TCGKB-API.md)).
- **Pokematch**: only after you turn on Pokematch uploads, it uploads your battle logs to Pokematch
  ([docs/POKEMATCH-API.md](POKEMATCH-API.md)).

Battle logs contain your and your opponents' in-game names, as the game's own Export text does. See
the README's [Privacy](../README.md#sealed-logs-and-leaderboards) section.
