# Runs in the `certificates` container, which has little more than sh and openssl.
set -eu
cd /certs

if openssl x509 -in server.pem -noout -checkend 604800 2>/dev/null &&
    openssl verify -CAfile ca.pem server.pem >/dev/null 2>&1; then
    exit 0
fi

# The key of the authority is not written to a file that stays, so nothing else can be signed.
openssl req -quiet -x509 -newkey rsa:2048 -noenc -days 365 -subj "/CN=Colimail test CA" \
    -addext "keyUsage=critical,keyCertSign" -keyout /tmp/ca.key -out ca.pem
openssl req -quiet -x509 -newkey rsa:2048 -noenc -days 365 -subj "/CN=localhost" \
    -CA ca.pem -CAkey /tmp/ca.key \
    -addext "basicConstraints=critical,CA:FALSE" \
    -addext "extendedKeyUsage=serverAuth" \
    -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" \
    -keyout /tmp/server.key -out server.pem

# OpenSSL only lets the owner read its key files, and there is no chmod here. The servers run as
# another user, and this key protects nothing but tests.
openssl pkey -in /tmp/server.key >server.key
