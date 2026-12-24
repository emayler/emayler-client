#!/bin/bash
# Launch the local GreenMail IMAP/SMTP test server (offset 3000 ports).
# IMAP 3143 / IMAPS 3993 / SMTP 3025 / SMTPS 3465 on 127.0.0.1
# Users: alice@test.emayl + bob@test.emayl, password "password123" (login with full email — .login=email)
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
JAR="$DIR/tools/greenmail-standalone.jar"
if [ ! -f "$JAR" ]; then
  mkdir -p "$DIR/tools"
  curl -fsSL -o "$JAR.part" https://repo1.maven.org/maven2/com/icegreen/greenmail-standalone/2.1.3/greenmail-standalone-2.1.3.jar
  echo "9457fdaf45ded6c87bf84a321a5ced4b4b5e72b1d03686b778df381378afc4c8  $JAR.part" | shasum -a 256 -c -
  mv "$JAR.part" "$JAR"
fi
exec java \
  -Dgreenmail.setup.test.imap -Dgreenmail.setup.test.smtp \
  -Dgreenmail.users.login=email \
  -Dgreenmail.users='alice:password123@test.emayl,bob:password123@test.emayl' \
  -jar "$JAR"
