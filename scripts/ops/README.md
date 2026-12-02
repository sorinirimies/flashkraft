# Runner host upkeep

For the machine that runs the Gitea Actions runner (`nadia-manjaro`). Not used by
CI itself.

## Why

Every Gitea Actions job gets its own Docker network. A job that is killed leaves
its network behind, and Docker's default pool holds only about 30 of them. When it
is full every job fails at once with

    Error response from daemon: all predefined address pools have been fully subnetted

## Install (once, on the runner host)

```sh
sudo install -m 644 scripts/ops/flashkraft-runner-prune.service /etc/systemd/system/
sudo install -m 644 scripts/ops/flashkraft-runner-prune.timer   /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now flashkraft-runner-prune.timer
```

It prunes unused networks older than six hours (and dangling images older than a
week) every day at about 04:15. Check with:

```sh
systemctl list-timers flashkraft-runner-prune.timer
journalctl -u flashkraft-runner-prune.service -n 20
```

Run it now, when the pool is already full: `sudo systemctl start flashkraft-runner-prune.service`.

## Bigger pool (optional, once)

`runner-docker-pools.json` gives Docker about 250 job networks instead of about 30,
so a bad week cannot fill it. Merge it into `/etc/docker/daemon.json` (do not
overwrite an existing file), then restart Docker with no job running:

```sh
sudo systemctl restart docker
```

Pick a `base` that does not overlap your LAN (here `192.168.1.0/24` is the LAN, so
`10.200.0.0/16` is clear).
