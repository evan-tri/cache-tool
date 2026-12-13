# Deploying cache-server on a VM

`setup.sh` has been run, unchanged, on a Google Compute Engine VM (December
2026); the remote timing numbers and the Grafana screenshot in the main README
come from that server, which was deleted after measuring to avoid ongoing
cost. The EC2 steps below have not been run. Nothing here
contacts a cloud service on its own: you create the VM, then run the script on
it.

## What you get

One Ubuntu VM running `cache-server` under systemd as the unprivileged `cache`
user, with TLS, an API key from a root-only file, and storage in
`/var/lib/cache-server`. The service restarts on failure and at boot. Metrics
are bound to `127.0.0.1:9100` on the VM and are not reachable from outside.

## Steps: Google Compute Engine

This is what was done for the measured deployment.

1. In the Cloud console, create a VM: Ubuntu LTS, x86_64. The measured server
   was an `e2-small` (2 vCPU, 2 GB RAM) in `us-central1-f`. An `e2-micro` (1 GB
   RAM) has not been tried; compiling on it may need swap, or build elsewhere. Check your account's
   free-tier and credit terms yourself; this repo does not state prices.
2. Firewall (VPC network -> Firewall), inbound:
   - TCP 50051, source your own IP only, applied to the VM through a target
     network tag.
   - SSH: the default network's `default-allow-ssh` rule allows port 22 from
     anywhere. Login is key-only, but you can narrow it to your IP.
   - Do not open 9100 (metrics, unauthenticated).
3. Put your SSH public key on the VM, either under the instance's SSH Keys
   (the last word of the key line is the username) or in
   `~/.ssh/authorized_keys` from the browser SSH session.
4. Get a Linux binary and this `deploy/` directory onto the VM, exactly as in
   step 3 of the EC2 steps below.
5. Run `sudo ./deploy/setup.sh --binary ./cache-server`. Without `--domain` it
   generates a self-signed certificate, and it looks up the VM's public IP and
   puts it in the certificate. This worked unchanged on GCE.
6. Read the key with `sudo cat /etc/cache-server/env`, and copy
   `/etc/cache-server/tls/server.pem` to each client for `--ca-cert`.

An ephemeral external IP changes if the VM is stopped and started, which
invalidates the self-signed certificate (delete it and re-run the script).
Reserve a static IP if the VM will be stopped.

To delete it: remove the VM, its boot disk if it was kept, any reserved
static IP, and the firewall rule.

## Steps: EC2 (not yet run)

1. In the AWS console, launch an Ubuntu LTS instance. Pick an instance type
   marked free-tier eligible for your account and check your account's current
   free-tier terms and storage limits yourself; they change, and this repo does
   not state prices.
2. Security group, inbound rules only:
   - TCP 22 (SSH) from your own IP, not 0.0.0.0/0
   - TCP 50051 (gRPC), from the client IPs that need it. Opening it to the
     world is possible because the API key and TLS protect it, but narrower is
     better.
   - TCP 80 from anywhere only if you use `--domain`, because Let's Encrypt
     validates over port 80 (needed again for renewals).
   - Do not open 9100 (metrics, unauthenticated).
3. Get a Linux binary onto the VM. Either build there
   (`sudo apt-get install -y build-essential curl git`, install Rust with
   rustup, `cargo build --release`, giving `target/release/cache-server`) or
   build elsewhere for x86_64 or aarch64 Linux to match the instance and `scp`
   it up. Copy this `deploy/` directory over as well.
4. Run the script on the VM:
   ```bash
   # With a DNS name pointing at the VM (Let's Encrypt)
   sudo ./deploy/setup.sh --binary ./cache-server --domain cache.example.com --email you@example.com

   # Without a domain (self-signed)
   sudo ./deploy/setup.sh --binary ./cache-server
   ```
   It is idempotent: re-running updates the binary and unit and keeps the
   existing API key and certificate.
5. Read the generated key: `sudo cat /etc/cache-server/env`.

## TLS tradeoffs

- Let's Encrypt (`--domain`): clients verify it with the system trust store, no
  `--ca-cert` needed. Requires a domain you control and port 80 open.
  The renewal hook copies the renewed files and restarts the service, which
  briefly drops in-flight transfers.
- Self-signed (default): works with a bare IP, but each client must be given
  the certificate (`/etc/cache-server/tls/server.pem`) and pass it as
  `--ca-cert`. It is valid for 365 days and its address list is fixed at
  creation (a changed public IP, for example after a stop/start without an
  Elastic IP, makes it invalid; delete the cert and re-run the script).

## Using it from a client

```bash
export CACHE_TOOL_API_KEY=<key from /etc/cache-server/env>
cache-tool --remote https://cache.example.com:50051 [--ca-cert server.pem] ...
```

The main README's Client section is the authority on flags.

## Logs and status

```bash
systemctl status cache-server
journalctl -u cache-server -f
```

## Teardown, to avoid charges

In the console: terminate the instance, delete any leftover EBS volumes, and
release any Elastic IP you allocated. Then check the Billing page and
resources in the region to confirm nothing is still running.
