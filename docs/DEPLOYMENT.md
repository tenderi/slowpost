# Deploying Slowpost

This guide runs one forum on a small Debian or Ubuntu server, with HTTPS from Caddy, email through an SMTP relay, and backups to Amazon S3. It should take about 30 minutes plus DNS propagation.

The reference server is the smallest UpCloud plan (1 core, 1 GB RAM, 10 GB disk). Any provider works.

## What you need

- A server running Debian 12+ or Ubuntu 24.04+, with SSH access as root.
- A domain name, with an A (and AAAA) record pointing at the server, e.g. `forum.example.org`.
- An SMTP relay account: Amazon SES, Mailgun, Postmark, or your own mail provider's SMTP. The server doesn't run a mail server.
- For backups, an AWS account (or any S3-compatible storage).

## 1. Install the forum

Download the release archive for your server and `SHA256SUMS` from the project's Releases page into an empty directory: `slowpost-x86_64-linux.tar.gz` for most servers, or `slowpost-aarch64-linux.tar.gz` for 64-bit ARM ones (a Raspberry Pi 3 or newer running a 64-bit system, or an ARM cloud server). `uname -m` on the server prints which one it is. The examples below use x86_64; for ARM, put `aarch64` in the file names. Check the download **before unpacking anything**, and stop if either check fails:

```sh
sha256sum -c --ignore-missing SHA256SUMS
```

That shows the download arrived intact (`--ignore-missing` skips the archive you didn't download). ARM archives exist from 0.4.0 on. Releases from 0.3.0 on also carry a signed build attestation, a statement signed through GitHub and Sigstore that this repository's release workflow built the archive from a given tag. With the GitHub CLI on any machine, check that it was built from the tag you meant (here v0.3.0):

```sh
gh attestation verify slowpost-x86_64-linux.tar.gz --repo tenderi/slowpost \
  --signer-workflow tenderi/slowpost/.github/workflows/release.yml \
  --source-ref refs/tags/v0.3.0
```

Then unpack and install:

```sh
tar xzf slowpost-x86_64-linux.tar.gz
cd slowpost
./deploy/install.sh ./slowpost forum.example.org
```

The script creates a `slowpost` system user and installs the binary to `/usr/local/bin/slowpost`. It writes `/var/lib/slowpost/config.toml` from the example, and starts the `slowpost` systemd service, which listens on `127.0.0.1:8080`.

Everything the forum keeps lives in `/var/lib/slowpost`:

| Path | What |
| --- | --- |
| `config.toml` | Address, time zone, mail relay (mode 600: it holds the SMTP password) |
| `forum.db` | The database (SQLite, WAL mode) |
| `uploads/` | Images, by month |

## 2. Configure email and the time zone

Edit `/var/lib/slowpost/config.toml`:

```toml
base_url = "https://forum.example.org"
listen = "127.0.0.1:8080"
timezone = "Europe/Helsinki"     # digests (and delivery times, with batches) follow this

[mail]
from = "Our forum <forum@example.org>"
smtp_host = "email-smtp.eu-north-1.amazonaws.com"
smtp_port = 587
security = "starttls"
smtp_username = "..."
smtp_password = "..."
```

If you'd rather keep the password out of the file, put `SLOWPOST_SMTP_PASSWORD=...` in `/etc/slowpost/env` (mode 600) instead. Then:

```sh
systemctl restart slowpost
sudo -u slowpost slowpost --config /var/lib/slowpost/config.toml test-email you@example.org
```

For mail to arrive rather than land in spam, the sending domain needs SPF and DKIM records; your relay's setup guide covers them.

### Addresses that don't work (optional, Amazon SES)

SES can tell the forum when an email comes back for good, or when its reader marks it as spam. The forum then stops sending that member digests, follow emails and reminders, and tells the admins by email. The member sees a note on every page, and can change the address or start the emails again. Sign-in links still go out, since the person has just asked for one. Without this, SES only warns you at the account level, and may stop your mail altogether if too much of it bounces.

1. Put `SLOWPOST_BOUNCE_SECRET=` and the output of `openssl rand -hex 32` in `/etc/slowpost/env` (mode 600), and restart Slowpost. The secret is part of the address below, so treat the address as a password.
2. In Amazon SNS, in the region you send from, create a **standard** topic, and a subscription to it with the protocol **HTTPS** and the endpoint `https://forum.example.org/hooks/ses/SECRET`. Leave raw message delivery off.
3. Open **Admin → Members** and choose **Allow it**, which confirms the subscription.
4. In SES, open your sending identity's **Notifications** and choose the topic for **Bounce** and **Complaint** feedback.

SES keeps its own list of addresses that bounced and won't try them again until you remove them there (**Suppression list**), even after the forum starts sending.

### Replies by email (optional)

With a mailbox the forum can read, members can answer digests and follow emails directly, and start threads by emailing a board's address (shown at the bottom of each board). Use a mailbox that accepts plus addressing (`forum+anything@example.org` arrives in `forum@example.org`); most providers do. Add:

```toml
[mail.incoming]
address = "forum@example.org"
imap_host = "imap.example.org"
imap_port = 993
username = "forum@example.org"
password = "..."        # or SLOWPOST_IMAP_PASSWORD in /etc/slowpost/env
```

The forum checks the mailbox every minute over TLS, posts what members sent (only from their own address), answers each with a short confirmation, and deletes handled messages. Give it a mailbox of its own: everything in it is read. `slowpost check-config` shows whether replies are on, and where they go.

## 3. HTTPS with Caddy

```sh
apt install caddy
cp deploy/Caddyfile /etc/caddy/Caddyfile      # change forum.example.org to your domain
systemctl reload caddy
```

Caddy is the only part strangers reach, so keep it current. On Ubuntu it comes from the community-maintained "universe" section, which can lag years behind (24.04 has 2.6.2, from 2022). There, install it from [Caddy's own repository](https://caddyserver.com/docs/install#debian-ubuntu-raspbian) instead, and add that repository to `Unattended-Upgrade::Origins-Pattern` in `/etc/apt/apt.conf.d/` so it updates by itself.

Caddy gets and renews the certificate by itself. Open `https://forum.example.org`: you should see the sign-in page.

HTTPS on a real domain name is also what makes passkeys work: browsers don't offer them on a plain IP address or over http (except on localhost), so the forum hides the option there.

Firewall: only 22, 80 and 443 need to be open. Slowpost itself listens on localhost only.

## 4. Become the first member

```sh
sudo -u slowpost slowpost --config /var/lib/slowpost/config.toml invite --admin
```

Open the printed link, choose a name and give your email address, then confirm from your inbox. As an admin:

1. **Admin → Boards**: create a few boards ("General", "Food", "Games"). Keep them few.
2. **Admin → Settings**: name the forum, choose its language (Finnish by default; members can switch to the other with the button in the header), and write the About page (the community's norms) in Finnish, English or both. Under **Pace**, posts appear at once by default; switch to batches at set times if the forum gets busy.
3. **Invite** your friends. Each invite link works once, for 7 days; send it however you like.

### Keep your admin powers in a separate account

You can take part as an ordinary member and use an admin account only when you need it:

1. You need two accounts with different email addresses. To make the second one, sign in as an admin and create an invite under **Invite** (tick **Make the new member an admin** if the new one is to be the admin account). Open the link in a private window.
2. Signed in as the admin account, go to **Admin → Members**, find the ordinary account, and choose **Manage → Let them act as …**. This gives away the account you're using, so do it only for people who should have all its powers.
3. If the ordinary account is an admin too, choose **Make a regular member** there.

From then on, sign in as the ordinary member. **Profile → Admin mode** switches to the admin account, and the red band at the top switches back; an hour without use does the same. Other members can't see the link. Admins can, and the admin log records every switch. Any admin can end a link from the same menu.

## 5. Backups to S3

Two tools, both from Debian/Ubuntu packages or their release pages:

- **Litestream** streams every database change to S3 within a minute.
- **restic** backs up images and the config file nightly, encrypted and deduplicated.

### The bucket

In the AWS console (or with the CLI), region `eu-north-1` (Stockholm):

1. Create a bucket, e.g. `slowpost-backups-yourname`. Block all public access (the default).
2. Turn on **versioning**. The server's key has to be able to delete, because both tools remove what they no longer need. With versioning, whatever it deletes or overwrites stays as an old version that it can't touch.
3. Add the lifecycle rule from `deploy/s3-lifecycle.json`, which expires old versions after 90 days so costs stay at cents a month. That is also how long you have to notice if someone takes over the server and deletes the backups:
   `aws s3api put-bucket-lifecycle-configuration --bucket BUCKET --lifecycle-configuration file://deploy/s3-lifecycle.json`
4. Create an IAM user for the server with the policy in `deploy/iam-policy.json` (replace `YOUR-BUCKET`). It can read and write objects but can't delete old versions or change the bucket. Make an access key for it.

### Litestream (database)

Install Litestream 0.5 from its [releases page](https://github.com/benbjohnson/litestream/releases) (the `linux-x86_64.deb`, or `linux-arm64.deb` on ARM), then:

```sh
dpkg -i litestream-*.deb
cp deploy/litestream.yml /etc/litestream.yml          # set the bucket name
cat > /etc/default/litestream <<'END'
AWS_ACCESS_KEY_ID=...
AWS_SECRET_ACCESS_KEY=...
END
chmod 600 /etc/default/litestream
install -D -m 644 deploy/litestream-env.conf /etc/systemd/system/litestream.service.d/env.conf
systemctl daemon-reload
systemctl enable --now litestream
journalctl -u litestream -n 20                         # look for "replicating to" and no warnings
```

The package's service reads no environment file of its own, so the drop-in (`litestream-env.conf`) is what hands it the credentials. Without it, Litestream starts but can't write to S3. The config is in Litestream 0.5's format. A 0.3-style file (`replicas:` with a `retention` per replica) still loads in 0.5, but the retention is ignored with only a warning, and snapshots are then kept for a day instead of 30.

### restic (images and config)

```sh
apt install restic
openssl rand -base64 32 > /etc/slowpost/restic.password && chmod 600 /etc/slowpost/restic.password
cp deploy/restic.env.example /etc/slowpost/restic.env && chmod 600 /etc/slowpost/restic.env   # fill it in
set -a; . /etc/slowpost/restic.env; set +a
restic init
cp deploy/slowpost-backup.service deploy/slowpost-backup.timer /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now slowpost-backup.timer
systemctl start slowpost-backup.service && journalctl -u slowpost-backup -n 20
```

Retention: database snapshots for 30 days (Litestream), and images and config as 7 daily, 4 weekly and 6 monthly snapshots (restic).

### Keep the keys off the server

The backups are only as good as their keys. Without `restic.password` nobody can decrypt the images, and without the bucket key in `/etc/default/litestream` a new server can't fetch the database. Keep a copy off the server. `deploy/secrets.sh` puts them in **AWS Secrets Manager**, in the same account as the bucket, together with `config.toml` and `/etc/slowpost/env`, so a new server gets its mail settings back too:

```sh
snap install aws-cli --classic
unset AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN   # left over from restic.env above
aws login --remote                      # your own AWS sign-in, not the server's backup key
./deploy/secrets.sh save slowpost/forum.example.org
```

It saves `litestream.yml`, `/etc/default/litestream`, `restic.env`, `restic.password`, `config.toml` and, if you keep mail passwords or the bounce secret there, `/etc/slowpost/env` as one secret (about $0.40 a month), creating it the first time, and prints only the names. Run it again whenever one of them changes, after adding the `[mail]` section, for example. The AWS variables have to be unset because they override the login: with the backup key in charge, Secrets Manager refuses. The server's own backup key is deliberately not allowed to read or write secrets; the `aws login` session runs out on its own. To do the same with a narrower user than your own, give it `secretsmanager:CreateSecret`, `DescribeSecret`, `PutSecretValue` and `GetSecretValue` on `arn:aws:secretsmanager:eu-north-1:ACCOUNT:secret:slowpost/*`.

A password manager works too, if you'd rather: copy the same files there by hand.

### If the backups are deleted

Someone who takes over the server can delete the backups, and can make the health page below say that all is well. So look at the bucket from another computer now and then, with your own login: `aws s3 ls s3://BUCKET --recursive | sort | tail -3` shows the newest files.

What was deleted can be brought back for 90 days, with your own login and not the server's key:

1. Deactivate the server's access key in IAM, so that nothing more is deleted.
2. A deleted file is only hidden by a *delete marker*. Remove the markers made since the break-in (change the date):

   ```sh
   aws s3api list-object-versions --bucket BUCKET --output text \
     --query "DeleteMarkers[?IsLatest && LastModified>='2027-01-31'].[Key,VersionId]" |
   while IFS=$'\t' read -r key version; do
     aws s3api delete-object --bucket BUCKET --key "$key" --version-id "$version"
   done
   ```
3. A file that was overwritten has its earlier versions in the same listing, under `Versions`. Copy the last good one over it with `aws s3api copy-object`.
4. Restore on a new server, with a new key.

### Show their age in the forum

**Admin → Health** shows how old each backup is, but only if something tells it: the forum has no keys to the backups. This small job looks in S3 every hour and writes down the time of the newest copy of each:

```sh
apt install jq
install -D -m 755 deploy/backup-status.sh /usr/local/lib/slowpost/backup-status
cp deploy/slowpost-backup-status.service deploy/slowpost-backup-status.timer /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now slowpost-backup-status.timer
systemctl start slowpost-backup-status && cat /var/lib/slowpost-status/backups
```

The file should have three times in it. An empty one means that backup couldn't be seen, and the page then says "Unknown" rather than guessing. While the file exists, the forum writes a mark to its database once an hour, so that a stopped replica can be told from a quiet forum. To keep the file elsewhere, set `backup_status` in `config.toml`. A replacement server needs these steps again.

### Test the restore before inviting anyone

Do this on a second, throwaway server, and again a couple of times a year:

1. Run `deploy/install.sh` there (any domain will do).
2. Install litestream (with the drop-in, as above) and restic, and put the keys back with `./deploy/secrets.sh load slowpost/forum.example.org` (after `aws login --remote` there), or copy the four files in by hand. Leave out `--config`: a drill keeps its own config. **Don't start or enable Litestream or `slowpost-backup.timer` there.** The copy would then write into the real forum's backups, and two servers replicating to the same place can make later restores fail. If you can, give the drill a read-only key instead of the server's. That works for restic too, because a drill reads it with `--no-lock`; so don't run a drill during the live server's nightly backup, which prunes.
3. Run `./deploy/restore.sh --drill --force`. It restores the database and images and starts Slowpost on the fresh install's own config, so the copy sends no email and never reads the real forum's inbox. Litestream and the nightly backup stay off on that server. The backed-up `config.toml` is left in `/root/slowpost-restored/` (root only), so you can check it came back too.
4. Point a test domain or an SSH tunnel at it (`ssh -L 8080:127.0.0.1:8080 test-server`), sign in, and check that the newest posts and a few images are there. Then delete the server.

### If the server is lost

The same steps rebuild the real forum on a new server, with `./deploy/secrets.sh load slowpost/forum.example.org --config` in step 2, which also puts the saved `config.toml` and `/etc/slowpost/env` (mail included) in place, and `./deploy/restore.sh --failover --force` in step 3. Use it only once the old server has stopped for good: failover keeps the `config.toml` from Secrets Manager, which may be newer than the nightly copy (that one is left in `/root/slowpost-restored/` to compare), or, without it, puts the backed-up `config.toml` in place (mail included), and starts Litestream and the nightly backup from the new server. Failover also installs the nightly backup's systemd units from the release. Don't run `restic init` or make a new password there: the copied `restic.env` and `restic.password` point at the existing repository. Both modes wait up to 30 seconds for Slowpost to answer. If it doesn't, or if the backups don't start, the script stops with an error before suggesting a DNS move, and `journalctl` says why. Afterwards, move the DNS record to the new server.

## Upgrading

Download the new release, check it as in step 1 (with the new tag), and run `./deploy/install.sh ./slowpost forum.example.org` again. It replaces the binary and restarts the service, and keeps the config. Database migrations run on start. Back up first if you're cautious: `litestream` already has the database, and `systemctl start slowpost-backup` covers the rest.

### Deploy on merge (optional)

If you run the forum from your own fork, GitHub Actions can deploy every change merged to `main` once CI passes on it (`.github/workflows/deploy.yml`). The workflow builds the static binary. If it is still `main`'s newest commit, `deploy/send.sh` pipes it over SSH to `deploy/receive.sh` on the server (an older CI run finishing late is skipped). The receiver:

1. Checks the upload: the SHA-256 that `send.sh` sent with it, and that it's a static x86-64 ELF of a plausible size. It never runs it: only the service does, as its own user.
2. Snapshots the database into `/var/backups/slowpost`, keeping the newest 5.
3. Swaps the binary, keeping the old one as `slowpost.prev`, and restarts.
4. Watches the service for 30 seconds. If the restart fails, or the service doesn't stay up and answer `/healthz`, it puts the snapshot and the old binary back and fails the workflow.

The database goes back as well because migrations run on start, and an older binary may refuse a newer database. Writes made in those 30 seconds are lost on a rollback. If the connection is lost or the workflow is cancelled, a complete upload is still deployed or rolled back to the end, and the log says which. The log is `/var/log/slowpost-deploy.log`. `deploy/test-deploy.sh` (run by CI) checks both scripts with stubs.

On the server, as root:

```sh
apt install sqlite3
install -D -m 755 deploy/receive.sh /usr/local/lib/slowpost/receive
ssh-keygen -t ed25519 -N '' -C slowpost-deploy -f /root/slowpost-deploy
echo "restrict,command=\"/usr/local/lib/slowpost/receive\" $(cat /root/slowpost-deploy.pub)" >> /root/.ssh/authorized_keys
```

Merging a change to `deploy/receive.sh` doesn't install it: run the `install` line again when the changelog says so.

The key can then only hand the server a Slowpost binary. The workflow builds in one job and sends from another, so the code that runs during a build (every dependency's) never has the key. In the repository's **Settings → Secrets and variables → Actions**:

- Secret `DEPLOY_SSH_KEY`: the contents of `/root/slowpost-deploy`. Then delete that file from the server.
- Secret `DEPLOY_HOST`: `root@forum.example.org`.
- Secret `DEPLOY_KNOWN_HOSTS`: the output of `ssh-keyscan -t ed25519 forum.example.org`, checked against the server's own key.
- Variable `DEPLOY_ENABLED`: `true`.

A deploy for a pull request from a fork never runs: the workflow only deploys CI runs for pushes to the repository's own `main`.

## Operations

- **Logs:** `journalctl -u slowpost`. Without a `[mail]` section, sign-in links show up here.
- **Health:** `curl http://127.0.0.1:8080/healthz` prints `ok`. **Admin → Health** shows whether the background work runs, whether email goes out, free disk space and the age of the backups. It doesn't alert anyone, and it can't be read while the forum is down, so keep an outside check on `/healthz` too.
- **Storage:** Admin → Settings shows total image storage; set a per-member quota there if needed.
- **A member changes email address:** they do it themselves under Profile → Email address, confirming from the new address. If they've lost the old address and can't sign in (no open session, no passkey), an admin can't change it for them: invite them again with the new address, and suspend the old account.
- **An announcement now** ("the server moves tonight"): with instant delivery, just post it. With batches, write it as an admin, send it, then press **Deliver now** on the waiting post.

## Running without Caddy

`listen = "unix:/run/slowpost/web.sock"` serves on a Unix socket, which suits an existing reverse proxy. Add `RuntimeDirectory=slowpost` to the unit so systemd creates `/run/slowpost`.
