#!/bin/sh
# =============================================================================
# EH3D-SERVER - deploy/eh3d-cert.sh
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
# Makes, or renews, the certificate of the HTTPS proxy: its own, fixed, ECDSA P-256, valid 825 days, ALWAYS with the same key, so that the phones and the
# screens (which pin the key) do not notice a renewal. Run it on the computer of the server with the names and addresses that the devices type:
#
#     sudo sh deploy/eh3d-cert.sh cm5.local 192.0.2.10
#
# It writes eh3d.key and eh3d.crt in /etc/caddy (the key is never replaced), a copy of the certificate in /etc/eh3d-server for tls_cert_file, and prints the
# fingerprint, the pin and the text of the pairing code. EH3D_CADDY_DIR, EH3D_SERVER_DIR and EH3D_KEY_GROUP change the folders and the group that reads the key.
set -eu

caddy_dir="${EH3D_CADDY_DIR:-/etc/caddy}"
server_dir="${EH3D_SERVER_DIR:-/etc/eh3d-server}"
key_group="${EH3D_KEY_GROUP:-caddy}"
days=825
key="$caddy_dir/eh3d.key"
cert="$caddy_dir/eh3d.crt"

fail() {
    echo "eh3d-cert: $*" >&2
    exit 1
}

[ "$#" -ge 1 ] || fail "give the names and addresses of the server, such as: cm5.local 192.0.2.10"
command -v openssl >/dev/null || fail "openssl is not installed"
[ -d "$caddy_dir" ] || fail "the folder $caddy_dir does not exist (install Caddy first)"

san=""
for name in "$@"; do
    case "$name" in
        "" | *[!A-Za-z0-9.:-]* | -*) fail "not a name or an address: '$name'" ;;
        *:*) entry="IP:$name" ;;
        *[!0-9.]*) entry="DNS:$name" ;;
        *) entry="IP:$name" ;;
    esac
    san="${san:+$san,}$entry"
done

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
umask 077

if [ ! -f "$key" ]; then
    # a certificate with no key means the key was lost: a new one would undo every pairing, so it is the person who decides
    [ ! -f "$cert" ] || fail "$cert exists but $key does not; restore the key, or move the certificate away to start again (every device pairs again)"
    openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$key"
    echo "eh3d-cert: a new key was made; keep a private copy of $key"
fi

cat >"$work/openssl.cnf" <<EOF
[req]
prompt = no
distinguished_name = dn
x509_extensions = ext
[dn]
CN = $1
[ext]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = $san
subjectKeyIdentifier = hash
EOF
openssl req -new -x509 -key "$key" -sha256 -days "$days" -config "$work/openssl.cnf" -out "$work/eh3d.crt"

cp "$work/eh3d.crt" "$cert"
chmod 644 "$cert"
chmod 640 "$key"
if [ "$(id -u)" = "0" ] && command -v getent >/dev/null && getent group "$key_group" >/dev/null; then
    chgrp "$key_group" "$key"
fi
if [ -d "$server_dir" ]; then
    cp "$work/eh3d.crt" "$server_dir/eh3d.crt"
    chmod 644 "$server_dir/eh3d.crt"
    copy="$server_dir/eh3d.crt"
else
    copy="$cert"
fi

fingerprint="$(openssl x509 -in "$cert" -noout -fingerprint -sha256 | sed 's/.*=//; s/://g' | tr 'A-F' 'a-f')"
spki="$(openssl x509 -in "$cert" -noout -pubkey | openssl pkey -pubin -outform DER | openssl dgst -sha256 -binary | openssl base64)"
ends="$(openssl x509 -in "$cert" -noout -enddate | sed 's/.*=//')"

echo "Certificate: $cert (valid until $ends)"
echo "server.cfg:  tls_cert_file = $copy"
echo "Fingerprint (watch and desktop programs, server_tls_pin; changes at every renewal):"
echo "  $fingerprint"
echo "Pin of the key (screens, server_pin; the same after a renewal):"
echo "  $spki"
echo "Pairing code (phones; Studio shows it as a QR code):"
echo "  eh3d-pin:$spki"
if command -v qrencode >/dev/null; then
    qrencode -t ansiutf8 "eh3d-pin:$spki"
fi
echo "Now reload the proxy: sudo systemctl reload caddy (and restart eh3d-server if tls_cert_file is new)."
