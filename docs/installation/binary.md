# Install the binary

délire is one executable with everything in it: pages, styles, translations and database migrations.

## Requirements

- Linux on amd64 or arm64. For another system, [build it](#build-it-yourself).
- The system's CA certificates and time zone data, packages `ca-certificates` and `tzdata` on most distributions. Without certificates, the server stops as it starts.

## 1. Download it

Take the number of the version you want from the [releases](https://github.com/driquet/delire/releases), and `arm64` instead of `amd64` if that is your machine:

```sh
VERSION=0.2.0 ARCH=amd64
URL=https://github.com/driquet/delire/releases/download/v$VERSION/delire-linux-$ARCH
curl -fLO "$URL" -fLO "$URL.sha256"
sha256sum -c delire-linux-$ARCH.sha256
sudo install delire-linux-$ARCH /usr/local/bin/delire
```

`sha256sum` must answer `OK`.

## 2. Try it

```sh
DELIRE_PUBLIC_URL=http://127.0.0.1:8080 delire serve
```

Open <http://127.0.0.1:8080> and create the first account, which is the administrator. The data goes to `./data`.

## 3. Install it as a service

With systemd, create a user for it:

```sh
sudo useradd --system --home-dir /var/lib/delire --shell /usr/sbin/nologin delire
```

Write the settings to `/etc/delire.toml`, readable by that user:

```toml
public_url = "https://read.example.com"
data_dir = "/var/lib/delire"
trust_proxy = true   # behind a reverse proxy only
```

Then the service, in `/etc/systemd/system/delire.service`:

```ini
[Unit]
Description=délire
Wants=network-online.target
After=network-online.target

[Service]
User=delire
StateDirectory=delire
StateDirectoryMode=0700
Environment=DELIRE_CONFIG=/etc/delire.toml
ExecStart=/usr/local/bin/delire serve
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now delire
```

Run other commands as the same user with the same configuration, or they would work on another database:

```sh
sudo -u delire DELIRE_CONFIG=/etc/delire.toml delire admin create-user alice@example.com --admin --password
```

On a new instance `/setup` is open to whoever gets there first: create the administrator, as above, before the instance can be reached from outside.

## 4. Put it behind a proxy

délire listens on `127.0.0.1:8080` and does not do https itself. See [Reverse proxy](reverse-proxy.md).

## Updating

[Back up](../administration/backup.md), read the [changelog](https://github.com/driquet/delire/blob/main/CHANGELOG.md), download and install the new version as in step 1, then restart the service:

```sh
sudo systemctl restart delire
```

## Build it yourself

This takes Rust 1.100 or later and a C compiler:

```sh
git clone https://github.com/driquet/delire
cd delire
make build
```

The result is `target/release/delire`.

To build the static Linux binaries for amd64 and arm64 from any machine that has Docker, run `make binaries`. They go to `dist/`, each with its SHA-256 checksum.
