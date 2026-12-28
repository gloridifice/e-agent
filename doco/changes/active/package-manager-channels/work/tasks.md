# Execution tasks

- [x] 1.1 Validate stable release inputs and publish the public Scoop bucket and Homebrew tap.
  - Design: [implementation](implement.md)
  - Acceptance: Use versioned stable assets, validate refresh and provide independent retries without release credentials.
- [x] 1.2 Prepare WinGet submission and verify the mise GitHub backend.
  - Acceptance: Use the official Setup with accurate user installation metadata, validate the manifest, and select only CLI assets for mise.
- [x] 2.1 Verify the four channels and document operation.
  - Dependencies: 1.1, 1.2
  - Acceptance: Record platform checks, external status, installation commands and any outstanding limitations.

## Verification
Verification: Downloaded the five v0.5.0 inputs and checked them against SHA256SUMS and GitHub digests. Replayed v0.4.4 → v0.5.0 with the real receipts in temporary directories; outputs matched the deployed manifests. Checked idempotence and rejection of downgrade, same-version replacement, preview, duplicate and corrupt inputs. All 10 [distribution tests](../../../../../tools/distribution/) passed. The [packaging CLI](../../../../../tools/package.py) check and actionlint passed.

- The [Scoop installation](https://github.com/gloridifice/scoop-bucket/actions/runs/52210044626) exercised the public bucket, both commands and uninstall on Windows. [Homebrew installation](https://github.com/gloridifice/homebrew-tap/actions/runs/52210028883) passed on Ubuntu and Apple Silicon, including Cask installation and removal without breaking the formula. No interactive macOS launch or notarization claim. Manual refresh passed on [Scoop](https://github.com/gloridifice/scoop-bucket/actions/runs/52210065573) and [Homebrew](https://github.com/gloridifice/homebrew-tap/actions/runs/52210060676).
- Isolated Windows mise resolved the unpinned selector to 0.4.4. Pinning 0.5.0 installed both expected executables byte-for-byte; both passed `--help`. The first anonymous API attempt was rate-limited. The [hosted channel checks](https://github.com/gloridifice/e-agent/actions/runs/52211851281) exercised the same selector on Windows and Linux. See the macOS job in that run for its result.
- The [WinGet tool](../../../../../tools/distribution/channels/winget.py) with `--tag v0.5.0 --submit` passed native validation and opened [PR 519371](https://github.com/microsoft/winget-pkgs/pull/519371). Did not replace the local installation or enable local manifests. Contributor CLA, upstream approval, indexing and optional future `WINGET_TOKEN` setup remain external. The hosted WinGet job validated all three manifests with WinGet 1.30.320; the downloaded artifact matched the files submitted upstream byte-for-byte. Installation commands were checked for agreement across the four README languages.
