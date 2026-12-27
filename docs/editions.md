# The three editions of Lumilite

One codebase and one `main` branch make three programs. There are no branches or copies to keep in step: a fix lands in
all three with the next push.

| | Public | Personal (your own PCs) | Pi |
| --- | --- | --- | --- |
| Build | `cargo build --release` | `--features lumi` | `--no-default-features --features headless,lumi` |
| Made by | `scripts\build_windows.ps1` | `scripts\build_windows.ps1 -Lumi` | `.github/workflows/build_pi.yml` |
| Release | `build-<n>`, marked latest | `lumi-<n>`, a pre-release | `pi-<n>` |
| Window | yes | yes | no, served to Lumi's Agent mode |
| Link to Lumi's server, her body and memory | not in the program | yes, still off until `LUMINITE_LUMI_LINK=1` | yes, the same |
| Sharing a PC's model with the Pi | not in the program | yes | yes |
| Strata | the released engine | Lumi's own build on an RTX 30 card, else the released one | - |
| The uncensored Qwen4 | not offered | offered | offered |

Each edition only ever updates to its own kind of release (`src/update.rs`). Both Windows installers go to the same place
and use the same data, so running the other one's installer switches a PC over. A model the public edition doesn't have
is no longer chosen after switching to it; its files stay on the disk.

## Keeping them apart

- The `lumi` feature in `Cargo.toml` is **off** unless asked for, so forgetting it makes the public edition, not a leak.
- What is personal is compiled only with it: `src/lumi_link/`, `src/model_share.rs`, `src/pi.rs`, `src/strata_lumi.rs`,
  their routes in `src/server.rs`, and one model in `src/local_plan.rs`. `src/off/` holds what the rest of the app hears
  instead ("there is no link").
- A new personal part goes behind `#[cfg(feature = "lumi")]`. If the public build must not contain it, add a word that
  only it has to the check in `scripts/build_windows.ps1`, which searches the finished public program and stops if it
  finds one.
- Run the tests both ways: `cargo test` and `cargo test --features lumi`. The release does.
- The source of all three is in this repository, and so is every release, for whoever can see the repository.

## Lumi's own build of Strata

`src/strata_lumi.rs` puts it beside the released engine and has Strata use it, when the card and version are the ones it
was made for; if it doesn't start, the released engine does. Settings -> This PC -> Engine build picks the other.
`scripts/strata_lumi.json` pins the file. To renew it: build it, run `scripts\strata_lumi.ps1 -From <strata.exe>`, raise
the number in `release`, and publish the exe as that release of this repository. When `RELEASE` in `src/strata.rs` moves
to a newer Strata, the old build no longer matches and the released engine is used until this one is rebuilt.
