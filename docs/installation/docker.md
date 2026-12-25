# Install with Docker

The image holds délire and nothing else. It runs as user 65532, listens on port 8080 and keeps its data in `/data`.

## Requirements

- Docker with Compose
- A reverse proxy with https, unless it is just to try it

## Just to try it

This runs délire on your own machine, without a proxy, and forgets everything when you stop it with Ctrl+C:

```sh
docker run --rm -p 127.0.0.1:8080:8080 -e DELIRE_PUBLIC_URL=http://127.0.0.1:8080 ghcr.io/driquet/delire:0.2
```

Open <http://127.0.0.1:8080> and create the first account. The steps below are for an instance to keep.

## 1. Get the compose file

Save this as `compose.yaml`, in a directory of its own:

```yaml
--8<-- "examples/compose.yaml"
```

## 2. Set the address

Set `DELIRE_PUBLIC_URL` to the address people will use. Every other setting is optional and goes in `environment` too: see the [configuration reference](../configuration/reference.md).

## 3. Start it

```sh
docker network create proxy   # if your proxy does not have one already
docker compose up -d
```

## 4. Create the first account

The first account is the administrator. On a new instance `/setup` is open to whoever gets there first, so create the account before the instance can be reached from outside:

```sh
docker compose exec delire delire admin create-user alice@example.com --admin --password
```

This prints a generated password. Log in with it, then change it under Settings, Security.

If people will log in through [single sign-on](../configuration/sso.md) only, skip this step: the first of them to log in becomes the administrator.

## 5. Put it behind your proxy

See [Reverse proxy](reverse-proxy.md).

## Optional: use a directory of the host

To keep the data in a directory instead of a volume, make it writable by user 65532:

```sh
mkdir data
sudo chown 65532:65532 data
```

Then replace `data:/data` with `./data:/data` and remove the `volumes` section at the end of the file. The same user must be able to read any secret file you mount, such as the one for `client_secret_file`.

## Optional: use a configuration file

Mount the file and name it in `DELIRE_CONFIG`:

```yaml
    environment:
      DELIRE_CONFIG: /etc/delire.toml
    volumes:
      - data:/data
      - ./delire.toml:/etc/delire.toml:ro
```

Do not pass `--config` to `serve` instead: commands run with `docker compose exec` would not see it, and could work with other settings than the server.

## Optional: build the image yourself

```sh
git clone https://github.com/driquet/delire
cd delire
make image IMAGE=delire:local
```

Then put `delire:local` as the `image` in the compose file. To update, run `git pull` and `make image IMAGE=delire:local` again.

## Updating

[Back up](../administration/backup.md) and read the [changelog](https://github.com/driquet/delire/blob/main/CHANGELOG.md) first. Then, in the directory of `compose.yaml`:

```sh
docker compose pull
docker compose up -d
```

The tag `0.2` gets the fixes to version 0.2 only. To move to the next version, change the tag first.
