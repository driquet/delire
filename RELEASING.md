# Releasing délire

How a version gets from this repository to the people who run it, step by step.

## Words

- **Tag**: a name on a commit, such as `v0.1.0`. Pushing one is what starts a release here.
- **GitHub release**: a page on GitHub for a tag, with notes and files to download.
- **GitHub Actions**: GitHub's machines, which run the files in `.github/workflows/`. Each run shows in the repository's **Actions** tab, green or red.
- **Image**: délire packed for Docker. A **registry** stores images; ghcr.io is GitHub's own.
- **Package**: what GitHub calls the image on its pages.

## What happens on its own

Pushing the tag `v0.1.0` runs `.github/workflows/release.yml`, which:

1. checks that the tag is the version in `Cargo.toml` and that `CHANGELOG.md` has a section for it;
2. runs the same checks as every push;
3. builds the binaries for amd64 and arm64;
4. pushes the image to `ghcr.io/driquet/delire`;
5. creates the GitHub release, with the binaries, their checksums and the changelog section;
6. publishes the documentation, unless the version is a release candidate such as `1.0.0-rc.1`. Between two releases, the site stays that of the last one.

If a step fails, the later ones do not run. All of this is free for a public repository, and there is no password or key to set up.

## Every release

1. **Choose the number.** Versions are `MAJOR.MINOR.PATCH`.

    | What changed | Before 1.0.0 | From 1.0.0 |
    |---|---|---|
    | Only fixes | 0.1.0 to 0.1.1 | 1.2.0 to 1.2.1 |
    | Something new | 0.1.1 to 0.2.0 | 1.2.1 to 1.3.0 |
    | Something people must adapt to: configuration, API, commands | 0.1.1 to 0.2.0 | 1.3.0 to 2.0.0 |

2. **Write it down.**
    - `Cargo.toml`: the new `version`. Then run `cargo check`, which updates `Cargo.lock`; the build fails without that.
    - `zensical.toml`: the version in `copyright`, shown at the foot of the documentation. `make docs` fails without that.
    - `CHANGELOG.md`: a new `## X.Y.Z` section above the others. Say what changes for users, and first what they must do when updating.
    - For a new minor or major version: the image tag in `README.md`, `examples/compose.yaml` and `docs/installation/docker.md`, and `VERSION` in `docs/installation/binary.md`.
3. **Check, commit and push.**

    ```sh
    make check docs release-notes
    git commit -am "release: X.Y.Z"
    git push
    ```

4. **Once CI is green, tag**, which starts the release. Follow it in the Actions tab:

    ```sh
    git tag -a vX.Y.Z -m "délire X.Y.Z"
    git push origin vX.Y.Z
    ```

5. **Check the result**: the release page, `docker pull ghcr.io/driquet/delire:X.Y.Z`, then the version at the foot of the [documentation](https://driquet.github.io/delire/).

Which image tags a version gets:

| Version | Image tags | On GitHub |
|---|---|---|
| `0.1.1` | `0.1.1`, `0.1` | Pre-release |
| `1.0.0-rc.1` | `1.0.0-rc.1` | Pre-release |
| `1.2.0` | `1.2.0`, `1.2`, `latest` | Latest release |

## When it goes wrong

- **The run failed for a passing reason**, such as the network: open it and choose **Re-run failed jobs**.
- **The run failed because of the code or the tag**, and there is no release and no image yet: fix it, commit, push, then move the tag.

    ```sh
    git push origin --delete v0.1.0
    git tag -d v0.1.0
    ```

    Then tag again.
- **The version is published, and bad**: leave it and release a fix, 0.1.1. Never publish other files under the same number: some people already have the first ones. If it is dangerous, say so at the top of its notes, with **Edit** on the release page.

## From alpha to 1.0.0

Release `0.2.0`, `0.3.0` and so on for as long as things move. 1.0.0 promises that updates within 1.x break nothing. Before it:

- [ ] You have used an alpha every day for some weeks.
- [ ] An update from one published version to the next worked on your own data.
- [ ] A backup was restored for real.
- [ ] Single sign-on, the reverse proxy and the phone app were tried on a real installation.
- [ ] You are ready to keep the API, the configuration and the commands as they are.

Then release it as any other. `latest` starts with it. In the same commit, remove "alpha" from `README.md` and `docs/index.md`, and the note on `latest` from `examples/compose.yaml`.

## Not on crates.io

[crates.io](https://crates.io) is the registry of Rust packages, free too. It stores source code, not programs: `cargo install delire` would download it and compile it on the user's machine, which takes Rust, a C compiler and some minutes.

Not now: people who host délire want the image or a binary. `publish = false` in `Cargo.toml` prevents doing it by accident. A published version can never be replaced, and seldom deleted. The one reason to go sooner is the name, which goes to whoever publishes first.

It would take:

1. An account on crates.io, through GitHub, with a verified email address, and a token for `cargo login`.
2. Removing `publish = false`.
3. `cargo publish --dry-run`, then `cargo publish`, at each release.
