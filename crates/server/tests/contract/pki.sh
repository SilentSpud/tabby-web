#!/bin/sh
# Throwaway PKI for the capture run, generated fresh each time so no key is ever committed.
set -eu
cd /pki
[ -f done ] && exit 0
apk add --no-cache openssl >/dev/null

openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=contract-ca" -keyout ca.key -out ca.pem 2>/dev/null

leaf() {
  name=$1 san=$2
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$name" -keyout "$name.key" -out "$name.csr" 2>/dev/null
  printf 'subjectAltName=%s\n' "$san" > "$name.ext"
  openssl x509 -req -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 \
    -extfile "$name.ext" -out "$name.pem" 2>/dev/null
}

leaf github "DNS:github.com,DNS:api.github.com"
leaf client "DNS:tabby-client"
leaf gateway-trusted "DNS:gateway-trusted"
# Signed by nobody: Django accepts it anyway without CONNECTION_GATEWAY_AUTH_CA (B4)
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=evil-gateway" \
  -keyout gateway-selfsigned.key -out gateway-selfsigned.pem 2>/dev/null

chmod 644 ./*
touch done
