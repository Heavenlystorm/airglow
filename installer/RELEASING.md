# Desktop releases

A normal release pairs `vVERSION` for Windows with `linux-vVERSION` for Linux on the same commit. Both need their own `docs/RELEASE_NOTES_<tag>.md`. The [release workflow](../.github/workflows/release.yml) starts from the Windows tag. The only single-platform exception is an exact numbered beta recorded as `workspace.metadata.release.windows-only-beta` in the tagged workspace. Stable always requires both platforms.

Before promotion, review the [desktop and physical hardware checks](linux/README.md#before-promoting-a-beta). Compare the tagged binaries, installers and packaged documentation with the intended version. The website and updater must keep pointing to Windows Stable through GitHub Latest. Linux uses its own tag and package type. Beta releases keep the prerelease flag on both platforms.

## Reusing a verified Linux build during an upstream outage

Only use this route if **neither platform has a release or draft** and the tagged build
stopped before publication. Leave both tags in place. Check the original job logs and
the release commit before continuing.

1. Find a successful **Linux desktop** push run on this repository's `main` branch at
   the exact commit of both tags. Check its build, package tests and desktop screenshots.
   Record the run ID and the `linux-packages` artifact's SHA-256 digest.
2. Dispatch **Release** from the reviewed workflow revision with the original Windows
   tag and that run ID in `linux_run`. Omit the run ID for a normal full rebuild.
3. Check that the Linux restore step logged the expected run ID, source commit and
   archive digest. It rejects pull requests, forks, different commits, failed runs,
   expired artifacts, changed bytes and unexpected filenames. The release runs the
   USB, install, repair, desktop and removal tests again before publishing.
4. Compare the public Linux files with the original CI checksums and verify both
   platforms' release attestations. Record the original Linux run, the release run and
   the workflow revision alongside the tagged application commit.

## Recovering an interrupted publication

[The publisher](release.py) creates drafts, verifies all assets, then publishes Linux before Windows. An interrupted run can leave a public Linux release and a Windows draft. A new run creates fresh drafts and cannot safely resume that pair.

1. Pause further publication. Record the failed workflow run, tagged commit, release IDs, public or draft state and the previous Windows Stable tag. Keep the original run's package artifacts, manifests and attestations. Never move a tag or overwrite a public asset to unblock a rerun.
2. Check both tags against the original build commit and the tagged release plan. Restore the **same run's** Windows artifacts into `dist/windows` and Linux artifacts into `dist/linux`. In a clean checkout of that commit, run `python3 -I installer/release.py check`. Compare every staged or published filename and GitHub SHA-256 digest, including the checksum manifests, with these artifacts. Verify the Windows installer alias and the versioned installer are identical.
3. **No release exists.** Once the original failure is fixed, the normal workflow can run again for the same tags. If only unpublished drafts exist, have the release owner confirm they belong to the failed run and remove those drafts before a fresh run. Preserve both tags.
4. **One platform is already public.** Leave the verified public side intact. With release authorization, finish the existing, verified companion draft using its original assets and platform notes. Check its prerelease flag before publishing. Only Windows Stable should take Latest. Stop if assets are missing, have changed, or the companion draft cannot be tied to the same build. Use a corrected, newly versioned pair after review if the original pair cannot be completed reliably.
5. **Both are public.** Verify the final state before taking further action. Check the release pages, download URLs, digests and update channels. A failed final verification can occur after publication has succeeded.

Confirm that Latest still names the previous Windows Stable release after a beta or names the new Windows tag after a completed stable pair. Verify Windows offers the standalone executable and `SHA256SUMS.txt`, and Linux offers the correct `.deb` or `.rpm` and matching `SHA256SUMS`. Keep private test reports and local review databases out of every release asset.
