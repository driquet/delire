# Backup and upgrade

Everything is in one SQLite database, `delire.db` in the data directory. Your configuration is not in it: keep a copy of that too.

## Back up

```sh
delire backup /var/backups/delire.db --force
```

This is safe while the server runs. Do not copy `delire.db` itself then: the copy could be incomplete.

- Run it as the server's user.
- Without `--force`, it refuses to replace a file. With it, the old copy is replaced only once the new one is complete.
- The copy holds password hashes and secrets, so only its owner can read it.
- A backup that is killed can leave a `.delire-*.tmp` file and, without `--force`, an empty file under the name you gave. Delete them.

With Docker, write it to `/data`, then copy it out:

```sh
docker compose exec delire delire backup /data/backup.db --force
docker compose cp delire:/data/backup.db ./backup.db
```

A backup on the same disk does not survive that disk: copy it to another machine, for instance every night from cron. The command prints nothing unless something is wrong.

## Restore

Stop the server, put the copy in place of `delire.db`, and remove `delire.db-wal` and `delire.db-shm` if they are there: they belong to the old database.

```sh
sudo systemctl stop delire
sudo rm -f /var/lib/delire/delire.db*
sudo install -o delire -g delire -m 600 /var/backups/delire.db /var/lib/delire/delire.db
sudo systemctl start delire
```

With Docker, do the same from a temporary container, as délire's image has no shell. This takes `backup.db` in the current directory:

```sh
docker compose stop
docker run --rm --volumes-from "$(docker compose ps -aq delire)" -v "$PWD:/backup:ro" alpine \
  sh -c 'cp /backup/backup.db /data/restored.db && rm -f /data/delire.db* && mv /data/restored.db /data/delire.db && chown 65532:65532 /data/delire.db'
docker compose start
```

## Upgrade

1. Back up.
2. Update [the image](../installation/docker.md#updating) or [the binary](../installation/binary.md#updating).
3. Restart. The database is brought up to date as the server starts.

An older version does not open a database that a newer one has updated. To go back, restore the backup.

## Export your own data

Each user can download their lists and items as JSON under Settings, Preferences. It is a copy to take elsewhere, not a backup: it holds nothing about other users, and no thumbnails.

## Move to another instance

Under Settings, Preferences, **Import a file**, with **délire** as the source, takes that export back, up to 20 MB:

- Each list goes into the same list if you are on it, else into one of the same name that you can edit, else into a new one that you own. Importing a file twice adds nothing twice.
- Items keep the day they were added and the day they expire, with your status, favourite, note and snoozes. What has expired since the export is in Archive.
- The feeds of lists you own come back too. Each starts like a feed just added, with its 5 newest entries, less the links the list already has.
- A new list gets its settings and the focuses that are not over. A list already there keeps its own, and its items stay as they are.
- The details of [papers](../using/items.md#papers) are not in the file: délire looks them up again.

To do again by hand: the members of your lists, your preferences, a reading break, API tokens, the addresses your feed reader follows, and thumbnails, which **Refresh** on an item brings back.

Lists shared with you are in the export, and become your own copies on the new instance. To keep sharing one, have one member import it and add the others as editors before they import theirs.

An export made by a newer version of délire may be refused: update the instance first.
