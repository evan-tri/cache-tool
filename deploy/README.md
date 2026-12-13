# Deploying cache-server on an EC2 VM

These are prepared instructions and scripts. They have not been run. Deploying,
and measuring remote cache hits from a client on another network, are done by
the repository owner. Nothing here contacts a cloud service.

## What you get

One Ubuntu VM running `cache-server` under systemd as the unprivileged `cache`
user, with TLS, an API key from a root-only file, and storage in
`/var/lib/cache-server`. The service restarts on failure and at boot. Metrics
are bound to `127.0.0.1:9100` on the VM and are not reachable from outside.

## Steps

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
