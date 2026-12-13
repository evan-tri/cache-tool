#!/usr/bin/env bash
# Sets up cache-server as a systemd service on a fresh Ubuntu VM.
# Run as root (sudo). Safe to re-run.
#
#   sudo ./setup.sh --binary ./cache-server [--domain cache.example.com --email you@example.com]
#
# --binary   path to a Linux cache-server binary (build it on the VM with
#            `cargo build --release` or copy one up with scp)
# --domain   get a Let's Encrypt certificate for this DNS name via certbot
#            (needs the name to resolve to this VM and port 80 open)
# --email    contact address for Let's Encrypt (required with --domain)
# Without --domain a self-signed certificate is generated. Clients must then
# trust it explicitly with --ca-cert; it protects against eavesdropping but
# not against an impersonator unless the client pins that exact certificate.
set -euo pipefail

BINARY=""
DOMAIN=""
EMAIL=""
PORT=50051

while [ $# -gt 0 ]; do
  case "$1" in
    --binary) BINARY="$2"; shift 2 ;;
    --domain) DOMAIN="$2"; shift 2 ;;
    --email) EMAIL="$2"; shift 2 ;;
    --port) PORT="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ "$(id -u)" -ne 0 ]; then
  echo "run as root (sudo)" >&2
  exit 1
fi
if [ -z "$BINARY" ] || [ ! -f "$BINARY" ]; then
  echo "--binary must point to a cache-server executable" >&2
  exit 2
fi
if [ -n "$DOMAIN" ] && [ -z "$EMAIL" ]; then
  echo "--email is required with --domain" >&2
  exit 2
fi

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
STORAGE=/var/lib/cache-server
CONF=/etc/cache-server
TLS_DIR="$CONF/tls"

# Service user and group. ssl-cert exists on Ubuntu; create it if not.
getent group ssl-cert >/dev/null || groupadd --system ssl-cert
id cache >/dev/null 2>&1 ||
  useradd --system --no-create-home --home-dir "$STORAGE" --shell /usr/sbin/nologin cache
usermod -aG ssl-cert cache

install -d -o cache -g cache -m 0750 "$STORAGE"
install -d -o root -g ssl-cert -m 0750 "$CONF" "$TLS_DIR"
install -m 0755 "$BINARY" /usr/local/bin/cache-server

# TLS material
CERT="$TLS_DIR/server.pem"
KEY="$TLS_DIR/server.key"
if [ -n "$DOMAIN" ]; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq certbot
  if [ ! -d "/etc/letsencrypt/live/$DOMAIN" ]; then
    certbot certonly --standalone --non-interactive --agree-tos \
      -m "$EMAIL" -d "$DOMAIN"
  fi
  # Copy on every renewal so the service user can read the files.
  HOOK=/etc/letsencrypt/renewal-hooks/deploy/cache-server.sh
  cat >"$HOOK" <<HOOK_EOF
#!/bin/sh
set -e
install -m 0640 -o root -g ssl-cert /etc/letsencrypt/live/$DOMAIN/fullchain.pem $CERT
install -m 0640 -o root -g ssl-cert /etc/letsencrypt/live/$DOMAIN/privkey.pem $KEY
systemctl restart cache-server || true
HOOK_EOF
  chmod 0755 "$HOOK"
  install -m 0640 -o root -g ssl-cert "/etc/letsencrypt/live/$DOMAIN/fullchain.pem" "$CERT"
  install -m 0640 -o root -g ssl-cert "/etc/letsencrypt/live/$DOMAIN/privkey.pem" "$KEY"
elif [ ! -f "$CERT" ]; then
  PUBLIC_IP="$(curl -fsS --max-time 5 https://checkip.amazonaws.com 2>/dev/null | tr -d '[:space:]' || true)"
  SAN="DNS:localhost,IP:127.0.0.1"
  [ -n "$PUBLIC_IP" ] && SAN="$SAN,IP:$PUBLIC_IP"
  openssl req -x509 -newkey rsa:2048 -keyout "$KEY" -out "$CERT" \
    -days 365 -nodes -subj "/CN=cache-server" \
    -addext "subjectAltName=$SAN" \
    -addext "basicConstraints=critical,CA:FALSE" \
    -addext "keyUsage=critical,digitalSignature,keyEncipherment" \
    -addext "extendedKeyUsage=serverAuth"
  chown root:ssl-cert "$CERT" "$KEY"
  chmod 0640 "$CERT" "$KEY"
  echo "self-signed certificate written to $CERT (valid 365 days, SAN: $SAN)"
  echo "copy it to clients and pass it as --ca-cert"
fi

# Environment file: created once, never overwritten, so re-running setup.sh
# keeps the existing key.
ENV_FILE="$CONF/env"
if [ ! -f "$ENV_FILE" ]; then
  umask 077
  API_KEY="$(openssl rand -hex 32)"
  {
    echo "CACHE_SERVER_API_KEY=$API_KEY"
    echo "CACHE_SERVER_ARGS=--addr 0.0.0.0:$PORT --tls-cert $CERT --tls-key $KEY --max-size-gb 10 --metrics-addr 127.0.0.1:9100"
  } >"$ENV_FILE"
  chown root:root "$ENV_FILE"
  chmod 0600 "$ENV_FILE"
  echo "generated an API key in $ENV_FILE (root only); read it with: sudo cat $ENV_FILE"
fi

install -m 0644 "$HERE/cache-server.service" /etc/systemd/system/cache-server.service
systemctl daemon-reload
systemctl enable cache-server >/dev/null
systemctl restart cache-server
sleep 1
systemctl --no-pager --lines=5 status cache-server || true
